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
    /// Show who is home, from the running hub.
    Presence {
        /// Also list every device the Deco reports, with the Deco unit it is on.
        #[arg(long)]
        clients: bool,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Show or control the security alarm of the running hub.
    Alarm {
        #[command(subcommand)]
        action: Option<AlarmAction>,
        #[command(flatten)]
        client: ClientArgs,
    },
    /// Write a plugin's config file from another source; needs no running hub.
    Import {
        #[command(subcommand)]
        what: ImportCommand,
    },
    /// Show an entity's recorded history from the running hub.
    History {
        /// The entity, for example `sensor.evelyn_temperature`.
        entity_id: String,
        /// How far back: `<n>m|h|d|w` ago or an RFC 3339 time; default 24h.
        #[arg(long)]
        since: Option<String>,
        /// The end, an RFC 3339 time; default now.
        #[arg(long)]
        until: Option<String>,
        /// Print comma-separated values instead of a table.
        #[arg(long)]
        csv: bool,
        /// Print statistics of this period instead of individual readings.
        #[arg(long, value_enum)]
        stats: Option<StatsArg>,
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

/// What `lar import` imports.
#[derive(Subcommand, Clone, Debug)]
pub enum ImportCommand {
    /// Import Dysons from Home Assistant's config entries or a Wi-Fi sticker.
    Dyson(DysonImportArgs),
    /// Import Home Assistant's hourly statistics into Lar's history; needs no running hub.
    History(HistoryImportArgs),
}

/// A statistics period on the command line.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatsArg {
    /// 5-minute windows.
    #[value(name = "5minute")]
    FiveMinute,
    /// Hours.
    #[value(name = "hour")]
    Hour,
}

/// The arguments of `lar import history` (Phase 3 plan section 5.12).
#[derive(Args, Clone, Debug)]
pub struct HistoryImportArgs {
    /// Home Assistant's `home-assistant_v2.db`.
    #[arg(long)]
    pub from: PathBuf,
    /// Only this entity. Repeat for several; default every numeric entity Lar has recorded.
    #[arg(long = "entity")]
    pub entities: Vec<String>,
    #[command(flatten)]
    pub client: ClientArgs,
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

/// An alarm mode that `lar alarm arm` accepts.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlarmMode {
    /// Someone is home; the doors are watched.
    Home,
    /// Nobody is home.
    Away,
    /// Everyone is asleep.
    Night,
}

/// The two positions of the auto-arm switch.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnOff {
    /// Switch on.
    On,
    /// Switch off.
    Off,
}

/// What `lar alarm` does; with none of these it shows the status.
#[derive(Subcommand, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlarmAction {
    /// Show the alarm's state, open doors and the auto-arm switch.
    Status,
    /// Arm the alarm in a mode.
    Arm {
        /// The mode to arm.
        #[arg(value_enum)]
        mode: AlarmMode,
        /// Arm even if a door is open (the open doors are bypassed).
        #[arg(long)]
        force: bool,
    },
    /// Disarm the alarm and stop the siren.
    Disarm,
    /// Sound the alarm now. This sounds the siren, so it needs --yes.
    Trigger {
        /// Confirm that you want the siren to sound.
        #[arg(long)]
        yes: bool,
    },
    /// Turn the nightly automatic arming on or off.
    AutoArm {
        /// The new position of the switch.
        #[arg(value_enum)]
        state: OnOff,
    },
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
        Command::Presence {
            clients,
            json,
            client,
        } => cli::presence(&client, clients, json),
        Command::History {
            entity_id,
            since,
            until,
            csv,
            stats,
            client,
        } => cli::history(
            &client,
            &entity_id,
            since.as_deref(),
            until.as_deref(),
            csv,
            stats,
        ),
        Command::Alarm { action, client } => cli::alarm(&client, action),
        Command::Import {
            what: ImportCommand::Dyson(args),
        } => import::dyson(&args),
        Command::Import {
            what: ImportCommand::History(args),
        } => import::history(&args),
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
    fn history_takes_its_options() {
        let cli = parse(&[
            "history",
            "sensor.a",
            "--since",
            "6h",
            "--until",
            "2026-11-08T00:00:00Z",
            "--csv",
            "--stats",
            "5minute",
            "--config",
            "/c",
        ])
        .unwrap();
        let Command::History {
            entity_id,
            since,
            until,
            csv,
            stats,
            client,
        } = cli.command
        else {
            panic!("not history");
        };
        assert_eq!(entity_id, "sensor.a");
        assert_eq!(since.as_deref(), Some("6h"));
        assert_eq!(until.as_deref(), Some("2026-11-08T00:00:00Z"));
        assert!(csv);
        assert_eq!(stats, Some(StatsArg::FiveMinute));
        assert_eq!(client.config, Some(PathBuf::from("/c")));
        assert!(matches!(
            parse(&["history", "sensor.a", "--stats", "hour"])
                .unwrap()
                .command,
            Command::History {
                stats: Some(StatsArg::Hour),
                ..
            }
        ));
    }

    #[test]
    fn stats_accepts_only_5minute_and_hour() {
        assert!(parse(&["history", "sensor.a", "--stats", "day"]).is_err());
        assert!(parse(&["history", "sensor.a", "--stats", "5m"]).is_err());
        assert!(parse(&["history"]).is_err());
    }

    #[test]
    fn import_history_needs_from_and_takes_repeated_entities() {
        assert!(parse(&["import", "history"]).is_err());
        let cli = parse(&[
            "import", "history", "--from", "ha.db", "--entity", "sensor.a", "--entity", "sensor.b",
        ])
        .unwrap();
        let Command::Import {
            what: ImportCommand::History(args),
        } = cli.command
        else {
            panic!("not an import history");
        };
        assert_eq!(args.from, PathBuf::from("ha.db"));
        assert_eq!(args.entities, ["sensor.a", "sensor.b"]);
    }

    #[test]
    fn help_lists_history() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        assert!(cmd.find_subcommand("history").is_some());
        let import = cmd.find_subcommand("import").unwrap();
        assert!(import.find_subcommand("history").is_some());
        assert!(import.find_subcommand("dyson").is_some());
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
