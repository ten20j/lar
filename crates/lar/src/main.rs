//! The `lar` binary. Stub (Phase 0 plan section 5.8): prints READY and waits; card W wires it up.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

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
    },
    /// Check a config directory and print every problem.
    Check {
        /// The config directory.
        #[arg(long)]
        config: PathBuf,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Serve {
            config: _,
            exit_when_ready,
        } => serve(exit_when_ready),
        Command::Check { config: _ } => {
            eprintln!("check: not implemented yet");
            ExitCode::from(2)
        }
    }
}

fn serve(exit_when_ready: bool) -> ExitCode {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("cannot start runtime: {e}");
            return ExitCode::from(1);
        }
    };
    rt.block_on(async {
        println!("READY 0");
        if std::io::stdout().flush().is_err() {
            return ExitCode::from(1);
        }
        if exit_when_ready {
            return ExitCode::SUCCESS;
        }
        wait_for_shutdown().await;
        ExitCode::SUCCESS
    })
}

async fn wait_for_shutdown() {
    use tokio::signal::unix::{SignalKind, signal};
    // If SIGTERM can't be hooked, Ctrl-C alone still works.
    match signal(SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        }
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}
