//! `cargo xtask startup`: time from spawn to `READY`, over several runs.

use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};

use crate::model::{Kind, Startup};
use crate::sample::{self, BuildSpec};

/// Runs the command.
pub fn run(args: &crate::StartupArgs) -> Result<()> {
    if args.host.is_some() {
        return crate::remote::startup(args);
    }
    if args.runs == 0 {
        bail!("--runs must be at least 1");
    }
    let ws = sample::workspace()?;
    let spec = BuildSpec {
        target: args.target.clone(),
        profile: args.profile.clone(),
        features: args.features.clone(),
        no_default_features: args.no_default_features,
    };
    let bin = sample::build_lar(&ws, &spec)?;
    let _lock = sample::measure_lock(&ws)?;

    let mut ready = Vec::new();
    let mut wall = Vec::new();
    for n in 1..=args.runs {
        let t0 = Instant::now();
        let out = Command::new(&bin)
            .args(["serve", "--exit-when-ready", "--config"])
            .arg(&args.config)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .with_context(|| format!("starting {}", bin.display()))?;
        let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if !out.status.success() {
            bail!("run {n}: lar exited with {}", out.status);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let ms =
            parse_ready(&text).with_context(|| format!("run {n}: no READY line in {text:?}"))?;
        ready.push(ms);
        wall.push(wall_ms);
    }

    let startup = Startup {
        runs: args.runs,
        ready_ms_p50: sample::percentile(&ready, 50.0).unwrap_or(0.0),
        ready_ms_p95: sample::percentile(&ready, 95.0).unwrap_or(0.0),
        wall_ms_p50: sample::percentile(&wall, 50.0).unwrap_or(0.0),
    };
    let mut report = sample::new_report(&ws, Kind::Startup, &spec);
    report.startup = Some(startup.clone());
    sample::write_report(&ws, &report)?;

    println!("| metric | value |\n|---|---|");
    println!("| runs | {} |", startup.runs);
    println!("| READY p50 | {:.1} ms |", startup.ready_ms_p50);
    println!("| READY p95 | {:.1} ms |", startup.ready_ms_p95);
    println!("| wall p50 | {:.1} ms |", startup.wall_ms_p50);
    Ok(())
}

/// Finds the `READY <ms>` line and returns its number.
pub(crate) fn parse_ready(stdout: &str) -> Option<f64> {
    stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("READY "))?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_line() {
        assert_eq!(parse_ready("READY 42\n"), Some(42.0));
        assert_eq!(parse_ready("noise\nREADY 7.5\n"), Some(7.5));
        assert_eq!(parse_ready("READY soon\n"), None);
        assert_eq!(parse_ready(""), None);
    }
}
