//! The `lar` binary (Phase 1 plan section 5.10): the command line and nothing else.
//! `serve.rs` runs the hub, `cli.rs` talks to a running one, `plugins.rs` lists what's compiled in.

mod cli;
mod hub;
mod import;
mod plugins;
mod serve;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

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
    /// Show the state of entities in the running hub.
    States {
        /// Only entities whose id, or object id, starts with this.
        prefix: Option<String>,
        /// Print every matching entity's attributes (one match always prints them).
        #[arg(long)]
        attributes: bool,
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Write a plugin's config file from another source; needs no running hub.
    Import {
        #[command(subcommand)]
        what: ImportCommand,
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

/// What `lar import` imports.
#[derive(Subcommand, Clone, Debug)]
pub enum ImportCommand {
    /// Import Dysons from Home Assistant's config entries or a Wi-Fi sticker.
    Dyson(DysonImportArgs),
}

/// A temperature unit on the command line.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitArg {
    /// Degrees Celsius.
    Celsius,
    /// Degrees Fahrenheit.
    Fahrenheit,
}

/// The arguments of `lar import dyson` (Phase 2 plan section 5.6).
#[derive(Args, Clone, Debug)]
#[command(group(ArgGroup::new("source").required(true).args(["from", "wifi_ssid"])))]
#[allow(dead_code)] // card IC reads these
pub struct DysonImportArgs {
    /// HA's `.storage/core.config_entries`, or `-` for stdin.
    #[arg(long)]
    pub from: Option<String>,
    /// With `--from`: `<serial>=<host>`, for entries without a host. Repeat for several.
    /// With `--wifi-ssid`: the Dyson's IP address or host name.
    #[arg(long = "host")]
    pub hosts: Vec<String>,
    /// The Dyson's Wi-Fi SSID from its sticker (DYSON-<serial>-<type>); the Wi-Fi password is read from stdin.
    #[arg(long, requires = "name")]
    pub wifi_ssid: Option<String>,
    /// With `--wifi-ssid`: what to call the Dyson.
    #[arg(long, requires = "wifi_ssid")]
    pub name: Option<String>,
    /// The temperature unit to write; the file's existing one if omitted.
    #[arg(long, value_enum)]
    pub temperature_unit: Option<UnitArg>,
    /// Overwrite a plugin file that was not written by `lar import`.
    #[arg(long)]
    pub force: bool,
    #[command(flatten)]
    pub client: ClientArgs,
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
        Command::States {
            prefix,
            attributes,
            client,
        } => cli::states(&client, prefix.as_deref(), attributes),
        Command::Import {
            what: ImportCommand::Dyson(args),
        } => import::dyson(&args),
        Command::Status { client } => cli::status(&client),
        Command::Password { client } => cli::password(&client),
        Command::Service { action, client } => cli::service(&client, action),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("lar").chain(args.iter().copied()))
    }

    #[test]
    fn states_takes_a_prefix_and_attributes() {
        let cli = parse(&["states", "office", "--attributes"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::States { prefix: Some(p), attributes: true, .. } if p == "office"
        ));
    }

    #[test]
    fn import_needs_exactly_one_source() {
        assert!(parse(&["import", "dyson"]).is_err());
        assert!(parse(&["import", "dyson", "--from", "-"]).is_ok());
        assert!(
            parse(&[
                "import",
                "dyson",
                "--from",
                "-",
                "--wifi-ssid",
                "DYSON-X",
                "--name",
                "n"
            ])
            .is_err()
        );
    }

    #[test]
    fn wifi_import_needs_a_name() {
        assert!(parse(&["import", "dyson", "--wifi-ssid", "DYSON-X"]).is_err());
        assert!(
            parse(&[
                "import",
                "dyson",
                "--wifi-ssid",
                "DYSON-X",
                "--name",
                "Office",
                "--host",
                "10.0.0.2",
                "--temperature-unit",
                "fahrenheit"
            ])
            .is_ok()
        );
    }

    #[test]
    fn from_import_takes_repeated_hosts() {
        let cli = parse(&[
            "import", "dyson", "--from", "f.json", "--host", "A=1", "--host", "B=2", "--force",
        ])
        .unwrap();
        let Command::Import {
            what: ImportCommand::Dyson(args),
        } = cli.command
        else {
            panic!("not an import");
        };
        assert_eq!(args.hosts, ["A=1", "B=2"]);
        assert!(args.force);
    }
}
