//! `cargo xtask budgets`: compare result files with `budgets.toml`.
//!
//! Two kinds of limit (format in Phase 0 plan card I):
//! - `[ceiling]`: absolute limits that always apply.
//! - `[ratchet]` + `[baseline.<target>]`: a number may not grow more than `max_growth_pct` over
//!   its baseline. A baseline of 0 means "not measured yet" and is skipped. Baselines describe
//!   the release profile, so other profiles are not ratcheted.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::model::Report;
use crate::sample;

/// The parsed `budgets.toml`.
#[derive(Debug, Default, Deserialize)]
pub struct Budgets {
    /// Absolute limits.
    #[serde(default)]
    pub ceiling: Ceiling,
    /// Growth allowance.
    #[serde(default)]
    pub ratchet: Ratchet,
    /// Per-target baselines.
    #[serde(default)]
    pub baseline: BTreeMap<String, Baseline>,
}

/// Absolute limits. A missing key means no limit.
#[derive(Debug, Default, Deserialize)]
pub struct Ceiling {
    /// Stripped binary size.
    pub binary_bytes: Option<u64>,
    /// Idle RSS (median).
    pub idle_rss_bytes: Option<u64>,
    /// Idle CPU, percent of one core.
    pub idle_cpu_pct_of_one_core: Option<f64>,
    /// Time to READY (median).
    pub ready_ms: Option<f64>,
}

/// How much a measured number may grow over its baseline.
#[derive(Debug, Default, Deserialize)]
pub struct Ratchet {
    /// Percent.
    #[serde(default)]
    pub max_growth_pct: f64,
}

/// Baseline numbers for one target. 0 means not set.
#[derive(Debug, Default, Deserialize)]
pub struct Baseline {
    /// Stripped binary size.
    #[serde(default)]
    pub binary_bytes: u64,
    /// Idle RSS (median).
    #[serde(default)]
    pub idle_rss_bytes: u64,
}

/// One comparison.
#[derive(Debug, PartialEq)]
pub struct Row {
    /// The result file.
    pub file: String,
    /// What was compared.
    pub metric: String,
    /// The measured value.
    pub value: f64,
    /// The limit it was compared with.
    pub limit: f64,
    /// Whether the value is over the limit.
    pub over: bool,
}

/// Runs the command.
pub fn run(args: &crate::BudgetsArgs) -> Result<()> {
    let ws = sample::workspace()?;
    let path = ws.root.join("budgets.toml");
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let budgets: Budgets =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let reports = load_reports(&args.results)?;
    let rows = check(&budgets, &reports);
    print_table(&rows);
    let over = rows.iter().filter(|r| r.over).count();
    if over > 0 {
        bail!("{over} budget check(s) failed");
    }
    Ok(())
}

fn load_reports(paths: &[PathBuf]) -> Result<Vec<(String, Report)>> {
    paths
        .iter()
        .map(|p| {
            let text =
                std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?;
            let r: Report =
                serde_json::from_str(&text).with_context(|| format!("parsing {}", p.display()))?;
            let name = p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            Ok((name, r))
        })
        .collect()
}

/// Compares every report with the budgets.
pub fn check(budgets: &Budgets, reports: &[(String, Report)]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (file, r) in reports {
        let mut add = |metric: &str, value: f64, limit: f64, over: bool| {
            rows.push(Row {
                file: file.clone(),
                metric: metric.into(),
                value,
                limit,
                over,
            });
        };
        let baseline = budgets.baseline.get(&r.build.target);
        // Baselines describe the release profile only.
        let ratchet_on = r.build.profile == "release";
        let allowed = |base: u64| base as f64 * (1.0 + budgets.ratchet.max_growth_pct / 100.0);

        if let Some(s) = &r.size {
            let v = s.stripped_bytes as f64;
            if let Some(c) = budgets.ceiling.binary_bytes {
                add("binary_bytes (ceiling)", v, c as f64, v > c as f64);
            }
            if let Some(b) = baseline.filter(|b| ratchet_on && b.binary_bytes > 0) {
                let lim = allowed(b.binary_bytes);
                add("binary_bytes (ratchet)", v, lim, v > lim);
            }
        }
        if let Some(i) = &r.idle {
            let rss = i.rss_bytes.p50 as f64;
            if let Some(c) = budgets.ceiling.idle_rss_bytes {
                add(
                    "idle_rss_bytes p50 (ceiling)",
                    rss,
                    c as f64,
                    rss > c as f64,
                );
            }
            if let Some(c) = budgets.ceiling.idle_cpu_pct_of_one_core {
                add(
                    "idle_cpu_pct (ceiling)",
                    i.cpu_pct_of_one_core,
                    c,
                    i.cpu_pct_of_one_core > c,
                );
            }
            if let Some(b) = baseline.filter(|b| ratchet_on && b.idle_rss_bytes > 0) {
                let lim = allowed(b.idle_rss_bytes);
                add("idle_rss_bytes p50 (ratchet)", rss, lim, rss > lim);
            }
        }
        if let (Some(s), Some(c)) = (&r.startup, budgets.ceiling.ready_ms) {
            add(
                "ready_ms p50 (ceiling)",
                s.ready_ms_p50,
                c,
                s.ready_ms_p50 > c,
            );
        }
    }
    rows
}

fn print_table(rows: &[Row]) {
    if rows.is_empty() {
        println!("No budgets apply to these results.");
        return;
    }
    println!("| file | metric | value | limit | status |\n|---|---|---|---|---|");
    for r in rows {
        println!(
            "| {} | {} | {} | {} | {} |",
            r.file,
            r.metric,
            num(r.value),
            num(r.limit),
            if r.over { "OVER" } else { "ok" }
        );
    }
}

fn num(v: f64) -> String {
    if v.fract() == 0.0 || v.abs() >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Build, Git, Host, Idle, Kind, Rss, Size, Startup};

    const BUDGETS: &str = include_str!("../tests/fixtures/budgets.toml");

    fn base(target: &str, profile: &str, kind: Kind) -> Report {
        Report {
            schema: 1,
            kind,
            git: Git {
                rev: "abc".into(),
                dirty: false,
            },
            date: "2026-11-08T10:00:00Z".into(),
            host: Host {
                name: "h".into(),
                os: "o".into(),
                arch: "a".into(),
                model: None,
                mem_bytes: None,
            },
            build: Build {
                target: target.into(),
                profile: profile.into(),
                features: vec![],
                rustc: "r".into(),
            },
            size: None,
            idle: None,
            startup: None,
        }
    }

    fn size(target: &str, profile: &str, bytes: u64) -> (String, Report) {
        let mut r = base(target, profile, Kind::Size);
        r.size = Some(Size {
            stripped_bytes: bytes,
        });
        ("size.json".into(), r)
    }

    fn idle(rss: u64, cpu: f64) -> (String, Report) {
        let mut r = base("x86_64-unknown-linux-gnu", "release", Kind::Idle);
        r.idle = Some(Idle {
            duration_s: 10,
            rss_bytes: Rss {
                p50: rss,
                max: rss,
                last: rss,
            },
            pss_bytes: None,
            phys_footprint_bytes: None,
            cpu_pct_of_one_core: cpu,
            threads: 1,
            wakeups_per_min: None,
            shutdown_ms: 1,
        });
        ("idle.json".into(), r)
    }

    fn budgets() -> Budgets {
        toml::from_str(BUDGETS).unwrap()
    }

    fn overs(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter(|r| r.over)
            .map(|r| r.metric.as_str())
            .collect()
    }

    #[test]
    fn under_budget() {
        let rows = check(
            &budgets(),
            &[
                size("x86_64-unknown-linux-gnu", "release", 4_000_000),
                idle(5_000_000, 0.1),
            ],
        );
        assert!(!rows.is_empty());
        assert!(overs(&rows).is_empty(), "{rows:?}");
    }

    #[test]
    fn over_ceiling() {
        let rows = check(
            &budgets(),
            &[
                size("aarch64-apple-darwin", "release", 16_000_000),
                idle(30_000_000, 0.9),
            ],
        );
        assert_eq!(
            overs(&rows),
            [
                "binary_bytes (ceiling)",
                "idle_rss_bytes p50 (ceiling)",
                "idle_cpu_pct (ceiling)",
                "idle_rss_bytes p50 (ratchet)"
            ]
        );
    }

    #[test]
    fn startup_ceiling() {
        let mut r = base("x86_64-unknown-linux-gnu", "release", Kind::Startup);
        r.startup = Some(Startup {
            runs: 3,
            ready_ms_p50: 1500.0,
            ready_ms_p95: 1600.0,
            wall_ms_p50: 1700.0,
        });
        let rows = check(&budgets(), &[("s.json".into(), r)]);
        assert_eq!(overs(&rows), ["ready_ms p50 (ceiling)"]);
    }

    #[test]
    fn ratchet_allows_small_growth_and_rejects_large() {
        // Baseline 4_000_000, 3 % growth allowed: limit 4_120_000.
        let t = "x86_64-unknown-linux-gnu";
        let ok = check(&budgets(), &[size(t, "release", 4_120_000)]);
        assert!(overs(&ok).is_empty(), "{ok:?}");
        let bad = check(&budgets(), &[size(t, "release", 4_120_001)]);
        assert_eq!(overs(&bad), ["binary_bytes (ratchet)"]);
    }

    #[test]
    fn zero_baseline_is_skipped() {
        // aarch64-apple-darwin has baseline 0: only the ceiling row exists.
        let rows = check(
            &budgets(),
            &[size("aarch64-apple-darwin", "release", 9_000_000)],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].metric, "binary_bytes (ceiling)");
    }

    #[test]
    fn ratchet_ignores_non_release_profiles() {
        let rows = check(
            &budgets(),
            &[size("x86_64-unknown-linux-gnu", "dev", 9_000_000)],
        );
        assert_eq!(rows.len(), 1);
        assert!(overs(&rows).is_empty());
    }

    #[test]
    fn idle_ratchet() {
        let rows = check(&budgets(), &[idle(8_000_000, 0.1)]);
        // Baseline 5_000_000 + 3 % = 5_150_000.
        assert_eq!(overs(&rows), ["idle_rss_bytes p50 (ratchet)"]);
    }

    #[test]
    fn empty_budgets_check_nothing() {
        let rows = check(&Budgets::default(), &[size("t", "release", u64::MAX / 2)]);
        assert!(rows.is_empty());
    }
}
