//! `zwave-cli`: talk to a Z-Wave stick without Lar (Phase 5 plan section 5.13).
//!
//! F0 only defines the command line. Card CL adds `info`, `backup`, `keys` and `watch` (with
//! `port.rs`); card IN adds `include` and `exclude` (in `pair.rs`).

mod backup;
mod info;
mod keys;
mod pair;
mod port;
mod watch;

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand};

/// Talk to a Z-Wave USB stick.
#[derive(Parser, Debug)]
#[command(name = "zwave-cli", version)]
struct Cli {
    /// The serial port. Without it, the only stick found is used.
    #[arg(long, global = true, value_name = "PATH")]
    port: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Show the stick and its nodes.
    Info,
    /// Save the stick's memory to a file (mode 0600).
    Backup {
        /// Where to write the backup.
        file: PathBuf,
        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
    },
    /// Make three new S2 keys and append them to a secrets file.
    Keys {
        /// Lar's `secrets.yaml`.
        #[arg(long, value_name = "FILE")]
        secrets: PathBuf,
    },
    /// Print every frame heard from the nodes.
    Watch {
        /// Lar's `secrets.yaml`, to decrypt S2 frames.
        #[arg(long, value_name = "FILE")]
        secrets: Option<PathBuf>,
        /// Also write what was heard to this file.
        #[arg(long, value_name = "FILE")]
        capture: Option<PathBuf>,
        /// Stop after this long, for example `90s` or `10m`.
        #[arg(long = "for", value_name = "DURATION", value_parser = parse_duration)]
        duration: Option<Duration>,
    },
    /// Remove a device from the network.
    Exclude {
        /// How long to wait for the device, for example `5m`.
        #[arg(long, value_name = "DURATION", default_value = "5m", value_parser = parse_duration)]
        wait: Duration,
    },
    /// Pair a device with S2.
    Include {
        /// Lar's `secrets.yaml`, which holds the S2 keys.
        #[arg(long, value_name = "FILE")]
        secrets: PathBuf,
        /// Do not ask for the PIN; grant S2 Unauthenticated only.
        #[arg(long)]
        no_pin: bool,
        /// How long to wait for the device, for example `5m`.
        #[arg(long, value_name = "DURATION", default_value = "5m", value_parser = parse_duration)]
        wait: Duration,
    },
}

/// A whole number with an optional unit: `90`, `90s`, `5m`, `2h`.
fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (digits, unit) = match text.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => text.split_at(i),
        None => (text, "s"),
    };
    let n: u64 = digits
        .parse()
        .map_err(|_| format!("`{text}` is not a duration; use a number with s, m or h"))?;
    let seconds = match unit {
        "s" => n,
        "m" => n.saturating_mul(60),
        "h" => n.saturating_mul(3600),
        _ => {
            return Err(format!(
                "`{text}` is not a duration; use a number with s, m or h"
            ));
        }
    };
    Ok(Duration::from_secs(seconds))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let port = cli.port.as_deref();
    match cli.command {
        Command::Info => info::run(port).await,
        Command::Backup { file, force } => backup::run(port, &file, force).await,
        Command::Keys { secrets } => keys::run(&secrets),
        Command::Watch {
            secrets,
            capture,
            duration,
        } => watch::run(port, secrets.as_deref(), capture.as_deref(), duration).await,
        Command::Include {
            secrets,
            no_pin,
            wait,
        } => pair::include(port, &secrets, no_pin, wait).await,
        Command::Exclude { wait } => pair::exclude(port, wait).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_have_optional_units() {
        assert_eq!(parse_duration("90"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_duration("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_duration("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("2h"), Ok(Duration::from_secs(7200)));
        assert!(parse_duration("").is_err());
        assert!(parse_duration("m").is_err());
        assert!(parse_duration("5x").is_err());
    }
}
