//! `cargo xtask`: Lar's footprint harness. Stub: cards H and J implement the commands.

mod budgets;
mod cross;
mod idle;
// The schema is used by cards H and J; until then nothing reads it.
#[allow(dead_code)]
mod model;
mod remote;
mod sample;
mod size;
mod startup;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Footprint measurements for Lar.
#[derive(Parser)]
#[command(about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build and record the stripped binary size.
    Size(SizeArgs),
    /// Measure idle memory, CPU and wakeups.
    Idle(IdleArgs),
    /// Measure time to READY.
    Startup(StartupArgs),
    /// Cross-compile for a target and record its size.
    Cross(CrossArgs),
    /// Compare result files with budgets.toml; exit 1 if anything is over.
    Budgets(BudgetsArgs),
}

/// Flags for `cargo xtask size`.
#[derive(Args, Debug)]
#[allow(dead_code)] // fields are read once cards H and J land
pub struct SizeArgs {
    /// Rust target triple (default: the host's).
    #[arg(long)]
    pub target: Option<String>,
    /// Cargo profile.
    #[arg(long, default_value = "release")]
    pub profile: String,
    /// Comma-separated cargo features.
    #[arg(long)]
    pub features: Option<String>,
    /// Build without the default features.
    #[arg(long)]
    pub no_default_features: bool,
}

/// Flags for `cargo xtask idle`.
#[derive(Args, Debug)]
#[allow(dead_code)] // fields are read once cards H and J land
pub struct IdleArgs {
    /// Config directory to run `lar serve` with.
    #[arg(long)]
    pub config: PathBuf,
    /// How long to sample, such as `10m`.
    #[arg(long, default_value = "10m")]
    pub duration: String,
    /// How long to wait after READY before sampling.
    #[arg(long, default_value = "60s")]
    pub warmup: String,
    /// Time between samples.
    #[arg(long, default_value = "30s")]
    pub interval: String,
    /// ssh alias to run on instead of this machine.
    #[arg(long)]
    pub host: Option<String>,
    /// Rust target triple.
    #[arg(long)]
    pub target: Option<String>,
    /// Cargo profile.
    #[arg(long, default_value = "release")]
    pub profile: String,
    /// Comma-separated cargo features.
    #[arg(long)]
    pub features: Option<String>,
    /// Build without the default features.
    #[arg(long)]
    pub no_default_features: bool,
}

/// Flags for `cargo xtask startup`.
#[derive(Args, Debug)]
#[allow(dead_code)] // fields are read once cards H and J land
pub struct StartupArgs {
    /// Config directory to run `lar serve` with.
    #[arg(long)]
    pub config: PathBuf,
    /// Number of runs.
    #[arg(long, default_value_t = 20)]
    pub runs: u32,
    /// ssh alias to run on instead of this machine.
    #[arg(long)]
    pub host: Option<String>,
    /// Rust target triple.
    #[arg(long)]
    pub target: Option<String>,
    /// Cargo profile.
    #[arg(long, default_value = "release")]
    pub profile: String,
    /// Comma-separated cargo features.
    #[arg(long)]
    pub features: Option<String>,
    /// Build without the default features.
    #[arg(long)]
    pub no_default_features: bool,
}

/// Flags for `cargo xtask cross`.
#[derive(Args, Debug)]
#[allow(dead_code)] // fields are read once cards H and J land
pub struct CrossArgs {
    /// Rust target triple.
    #[arg(long)]
    pub target: String,
    /// Cargo profile.
    #[arg(long, default_value = "release")]
    pub profile: String,
    /// Comma-separated cargo features.
    #[arg(long)]
    pub features: Option<String>,
}

/// Arguments for `cargo xtask budgets`.
#[derive(Args, Debug)]
#[allow(dead_code)] // fields are read once cards H and J land
pub struct BudgetsArgs {
    /// Result JSON files to check.
    #[arg(required = true)]
    pub results: Vec<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Size(a) => size::run(&a),
        Command::Idle(a) => idle::run(&a),
        Command::Startup(a) => startup::run(&a),
        Command::Cross(a) => cross::run(&a),
        Command::Budgets(a) => budgets::run(&a),
    }
}
