//! The result-file schema (Phase 0 plan section 5.8).

use serde::{Deserialize, Serialize};

/// One measurement result, written to `bench/results/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Schema version; bump on incompatible changes.
    pub schema: u32,
    /// Which block below is filled in.
    pub kind: Kind,
    /// The commit measured.
    pub git: Git,
    /// RFC 3339 UTC time of the measurement.
    pub date: String,
    /// The machine the binary ran on.
    pub host: Host,
    /// How the binary was built.
    pub build: Build,
    /// Present when `kind` is `size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    /// Present when `kind` is `idle`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle: Option<Idle>,
    /// Present when `kind` is `startup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup: Option<Startup>,
}

/// The kind of measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Stripped binary size.
    Size,
    /// Idle memory, CPU and wakeups.
    Idle,
    /// Time to READY.
    Startup,
}

/// Source revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Git {
    /// Short commit hash.
    pub rev: String,
    /// Whether the tree had uncommitted changes.
    pub dirty: bool,
}

/// Machine description. Values the OS can't provide are `null`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    /// A short name, such as an ssh alias.
    pub name: String,
    /// OS name and version.
    pub os: String,
    /// CPU architecture.
    pub arch: String,
    /// Hardware model, if known.
    pub model: Option<String>,
    /// Physical memory, if known.
    pub mem_bytes: Option<u64>,
}

/// Build description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Build {
    /// Rust target triple.
    pub target: String,
    /// Cargo profile.
    pub profile: String,
    /// Enabled cargo features.
    pub features: Vec<String>,
    /// `rustc --version` output.
    pub rustc: String,
}

/// Binary size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    /// Size of the stripped binary.
    pub stripped_bytes: u64,
}

/// Idle behaviour over a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Idle {
    /// How long the samples span.
    pub duration_s: u64,
    /// Resident set size.
    pub rss_bytes: Rss,
    /// Proportional set size (Linux), else `null`.
    pub pss_bytes: Option<u64>,
    /// Physical footprint (macOS), else `null`.
    pub phys_footprint_bytes: Option<u64>,
    /// CPU use as a percentage of one core.
    pub cpu_pct_of_one_core: f64,
    /// Thread count.
    pub threads: u32,
    /// Wakeups per minute, if the OS reports them.
    pub wakeups_per_min: Option<f64>,
    /// Time from SIGTERM to exit.
    pub shutdown_ms: u64,
}

/// Summary of the RSS samples.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rss {
    /// Median.
    pub p50: u64,
    /// Largest.
    pub max: u64,
    /// Final sample.
    pub last: u64,
}

/// Startup timing over several runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Startup {
    /// How many runs.
    pub runs: u32,
    /// Median READY time reported by `lar`.
    pub ready_ms_p50: f64,
    /// 95th percentile READY time.
    pub ready_ms_p95: f64,
    /// Median wall time from spawn to exit.
    pub wall_ms_p50: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"{
  "schema": 1,
  "kind": "size",
  "git": { "rev": "abc1234", "dirty": false },
  "date": "2026-11-08T10:00:00Z",
  "host": { "name": "mac-mini", "os": "macOS 26.1", "arch": "aarch64", "model": "Macmini9,1", "mem_bytes": 8589934592 },
  "build": { "target": "aarch64-apple-darwin", "profile": "release", "features": ["ntfy", "store-sqlite"], "rustc": "rustc 1.xx.0" },
  "size": { "stripped_bytes": 0 },
  "idle": {
    "duration_s": 600,
    "rss_bytes": { "p50": 0, "max": 0, "last": 0 },
    "pss_bytes": null,
    "phys_footprint_bytes": null,
    "cpu_pct_of_one_core": 0.0,
    "threads": 0,
    "wakeups_per_min": 0.0,
    "shutdown_ms": 0
  },
  "startup": { "runs": 20, "ready_ms_p50": 0, "ready_ms_p95": 0, "wall_ms_p50": 0 }
}"#;

    #[test]
    fn example_round_trips() {
        let report: Report = serde_json::from_str(EXAMPLE).unwrap();
        assert_eq!(report.kind, Kind::Size);
        assert_eq!(report.idle.as_ref().unwrap().pss_bytes, None);
        // Compare as structs: JSON `0` and `0.0` are the same number for our f64 fields.
        let text = serde_json::to_string(&report).unwrap();
        let again: Report = serde_json::from_str(&text).unwrap();
        assert_eq!(again, report);
        assert_eq!(report.startup.as_ref().unwrap().runs, 20);
    }

    #[test]
    fn only_the_matching_block_is_written() {
        let mut report: Report = serde_json::from_str(EXAMPLE).unwrap();
        report.idle = None;
        report.startup = None;
        let v = serde_json::to_value(&report).unwrap();
        assert!(v.get("size").is_some());
        assert!(v.get("idle").is_none() && v.get("startup").is_none());
    }

    #[test]
    fn nulls_stay_null() {
        let report: Report = serde_json::from_str(EXAMPLE).unwrap();
        let v = serde_json::to_value(&report).unwrap();
        assert!(v["idle"]["pss_bytes"].is_null());
        assert!(v["idle"]["phys_footprint_bytes"].is_null());
    }
}
