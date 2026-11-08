//! The `lar` binary (Phase 1 plan section 5.10): the command line and nothing else.
//! `serve.rs` runs the hub, `cli.rs` talks to a running one, `plugins.rs` lists what's compiled in.

mod cli;
mod hub;
mod plugins;
mod serve;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, Parser, Subcommand};

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Lar: a small home-automation hub.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the hub.
    Serve {
        /// The config directory.
        #[arg(long)]
        config: PathBuf,
        /// Exit as soon as READY is printed (used to time startup).
        #[arg(long)]
        exit_when_ready: bool,
        /// Also write the log to this file, rotating it by size.
        #[arg(long)]
        log_file: Option<PathBuf>,
    },
    /// Check a config directory and print every problem.
    Check {
        /// The config directory.
        #[arg(long)]
        config: PathBuf,
    },
    /// Run an automation now in the running hub, wait for it, and print the outcome and trace.
    Run {
        /// The automation's id.
        automation_id: String,
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Call an action in the running hub and print the response.
    Call {
        /// The action, as `domain.name`.
        action: String,
        /// An entity to aim the action at. Repeat for several.
        #[arg(long = "target")]
        targets: Vec<String>,
        /// The action's data, as a JSON object.
        #[arg(long)]
        data: Option<String>,
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Show the running hub's plugins, automations and entity count.
    Status {
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Set the web UI password, read as one line from stdin (what you type is visible).
    Password {
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Install, remove or inspect the background service.
    Service {
        #[command(subcommand)]
        action: ServiceAction,
        #[command(flatten)]
        client: ClientArgs,
    },
}

/// How a command that talks to a running hub finds its config directory.
#[derive(Args, Clone, Debug)]
pub struct ClientArgs {
    /// The config directory; defaults to the LAR_CONFIG environment variable. The command reads
    /// `api.listen` from its lar.yaml and authenticates with its `api-token` file.
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
}

impl ClientArgs {
    /// `--config`, else `$LAR_CONFIG`.
    pub fn config_dir(&self) -> Option<PathBuf> {
        self.config
            .clone()
            .or_else(|| std::env::var_os("LAR_CONFIG").map(PathBuf::from))
    }
}

/// What `lar service` does.
#[derive(Subcommand, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    /// Install and start the background service.
    Install,
    /// Stop and remove the background service.
    Uninstall,
    /// Show whether the background service is running.
    Status,
}

fn main() -> ExitCode {
    let started = Instant::now();
    match Cli::parse().command {
        Command::Serve {
            config,
            exit_when_ready,
            log_file,
        } => serve::serve(&config, exit_when_ready, log_file.as_deref(), started),
        Command::Check { config } => serve::check(&config),
        Command::Run {
            automation_id,
            client,
        } => cli::run(&client, &automation_id),
        Command::Call {
            action,
            targets,
            data,
            client,
        } => cli::call(&client, &action, &targets, data.as_deref()),
        Command::Status { client } => cli::status(&client),
        Command::Password { client } => cli::password(&client),
        Command::Service { action, client } => cli::service(&client, action),
    }
}
