mod approvals;
mod change_log;
mod commands;
mod control;
mod error;
mod folder;
mod identity;
mod looks;
mod requests;
mod ring_buffer;
mod room;
mod sampler;
mod server;
mod update;
mod viewer;
mod visitor;
mod watch;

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
use mako_watcher::StateFile;
use requests::Requests;
use update::Orders;
use watch::Job;

const APPROVALS_HELP: &str = "\
List the Makos that this agent approved, with the ID that revoke takes.

Usage: mako-agent approvals [--state <folder>]

Options:
  --state <folder>   The folder of the agent, when it is not the usual one";
const APPROVE_HELP: &str = "\
Approve a Mako that asks this agent for approval.

Usage: mako-agent approve [CODE] [--state <folder>]

With no CODE it shows the requests that wait and asks. With the CODE that
Mako shows, such as 7KQM-2XRD, it approves that request and asks nothing.
Run it as the user that the agent runs as.

Options:
  --state <folder>   The folder of the agent, when it is not the usual one";
const HELP: &str = "\
{about}

{usage-heading} {usage}

Commands:
  approve [CODE]   Approve a Mako that asks, after you compare its code
  approvals        List the Makos that this agent approved
  revoke <ID>      Take back one approval
  run              Serve stats until stopped (the default)
  update           Install the newest version now, also with --no-update;
                   restart the agent to run it
  help             Print this message or the help of a command

Options:
{options}";
const REVOKE_HELP: &str = "\
Take back one approval. That Mako can ask again.

Usage: mako-agent revoke <ID> [--state <folder>]

Options:
  --state <folder>   The folder of the agent, when it is not the usual one";

/// Serves this host's stats to Mako.
#[derive(Parser)]
#[command(help_template = HELP, version)]
struct Cli {
  #[command(subcommand)]
  command: Option<Command>,
  /// The folder that holds the certificate, the last seven days of readings and the change log
  #[arg(env = "MAKO_AGENT_STATE", global = true, long, value_name = "FOLDER")]
  state: Option<PathBuf>,
  /// Watch other hosts and send alerts about them, also while Mako is closed; you set it up in Mako
  // `run` has it too, with its environment.
  #[arg(long)]
  watch: bool,
}

#[derive(Subcommand)]
enum Command {
  /// List the Makos that this agent approved
  #[command(override_help = APPROVALS_HELP)]
  Approvals,
  /// Approve a Mako that asks, after you compare its code
  #[command(override_help = APPROVE_HELP)]
  Approve {
    #[arg(value_name = "CODE")]
    code: Vec<String>,
  },
  /// Take back one approval
  #[command(override_help = REVOKE_HELP)]
  Revoke {
    #[arg(value_name = "ID")]
    id: Option<String>,
  },
  /// Serve stats until stopped (the default)
  Run(Run),
  /// Print the token that Mako 26.12.1 asks for
  #[command(hide = true)]
  Token,
  /// Install the newest version now, also with --no-update; restart the agent to run it
  Update,
}

/// How this program goes on once a command is done.
enum End {
  Code(ExitCode),
  /// An update put a new version there to start.
  Restart(PathBuf),
}

#[derive(Parser)]
struct Run {
  /// The address and port to listen on
  #[arg(default_value_t = every_address(), env = "MAKO_AGENT_LISTEN", long)]
  listen: SocketAddr,
  /// Keep to yourself what this host is and what runs on it: its hardware, software, containers and open ports; without
  /// this, anyone who can reach the port can read that and every change to it
  #[arg(env = "MAKO_AGENT_NO_INVENTORY", long)]
  no_inventory: bool,
  /// Refuse the order to update that Mako can send; without this, anyone who can reach the port can send it
  #[arg(env = "MAKO_AGENT_NO_UPDATE", long)]
  no_update: bool,
  /// Watch other hosts and send alerts about them, also while Mako is closed; you set it up in Mako
  #[arg(env = "MAKO_AGENT_WATCH", long)]
  watch: bool,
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
  let cli = Cli::parse();
  let result = runtime.block_on(run(cli));
  // Everything the old version holds, such as its port, must be free before the new one starts.
  runtime.shutdown_timeout(Duration::from_secs(5));
  match result {
    Ok(End::Code(code)) => code,
    Ok(End::Restart(program)) => mako_updater::start(&program).unwrap_or_else(|error| fail(&error.into())),
    Err(error) => fail(&error),
  }
}

/// Does what the command line asks.
async fn run(cli: Cli) -> Result<End, Error> {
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
    Command::Approvals => Ok(End::Code(commands::approvals(&folder).await.print())),
    Command::Approve {
      code,
    } => {
      // A code with a space between its groups arrives as two arguments.
      let code = (!code.is_empty()).then(|| code.join(" "));
      let reply = commands::approve(&folder, code.as_deref()).await;
      Ok(End::Code(reply.print()))
    }
    Command::Revoke {
      id,
    } => Ok(End::Code(commands::revoke(&folder, id.as_deref()).await.print())),
    Command::Run(Run {
      listen,
      no_inventory,
      no_update,
      watch,
    }) => {
      let watches = watch || cli.watch;
      let identity = Identity::load(&folder)?;
      let listener = server::bind(listen)?;
      eprintln!("mako-agent {} listens on {}", Updater::VERSION, listener.local_addr()?);
      // This agent holds the folder until this function returns, so that the version after an update can have it.
      // Without a way to confirm one, there is no approval to offer.
      let (hold, control) = match folder::hold(&folder) {
        Ok(hold) => match Control::open(&hold.folder).await {
          Ok(control) => (Ok(hold), Some(control)),
          Err(refusal) => (Err(refusal), None),
        },
        Err(refusal) => (Err(refusal), None),
      };
      let is_held = hold.is_ok();
      let approvals = Approvals::open(hold);
      if let Some(refusal) = approvals.refusal() {
        eprintln!("mako-agent: offering no approval: {refusal}");
      }
      let requests = Requests::new(&approvals, mako_model::fingerprint(&identity.certificate));
      if let Some(control) = control {
        tokio::spawn(control.serve(requests.clone()));
      }
      let watcher = if watches && is_held {
        Some(watch::start(&folder)?)
      } else {
        None
      };
      let job = match &watcher {
        Some(watcher) => Job::On(watcher.handle()),
        None if watches => {
          eprintln!("mako-agent: watching no host and sending no alert, since this agent does not hold its folder");
          Job::NoFolder
        }
        None => Job::Off(StateFile::new(&folder)),
      };
      let samples = sampler::start(&folder)?;
      let looks = if no_inventory {
        looks::turn_off(&folder);
        None
      } else {
        Some(looks::start(&folder))
      };
      let updater = (!no_update).then(Updater::agent);
      let orders = Orders::new(match &updater {
        None => UpdateOrders::Off,
        Some(updater) if updater.can_install() => UpdateOrders::Accepted,
        Some(_) => UpdateOrders::Impossible,
      });
      let updater = updater.filter(Updater::can_install);
      let update = update::watch(updater, &orders);
      let end = server::serve(
        listener,
        &identity,
        (&samples, looks.as_ref()),
        &orders,
        &requests,
        &job,
        update,
      )
      .await;
      // It has to be done with its file before the next version gets the folder.
      if let Some(watcher) = watcher {
        watcher.stop().await;
      }
      end.map(End::Restart)
    }
    Command::Token => {
      eprintln!("only Mako 26.12.1 needs this token; a newer one asks for this host's address alone");
      println!("{}", Identity::load(&folder)?.token());
      Ok(End::Code(ExitCode::SUCCESS))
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
      Ok(End::Code(ExitCode::SUCCESS))
    }
  }
}
