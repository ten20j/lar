//! Process samplers (/proc, ps, footprint, top) and helpers shared by the measuring commands.
//!
//! Everything that parses tool output is a pure function over text so it can be tested against
//! captured output in `xtask/tests/fixtures/`. A value that can't be parsed becomes `None`,
//! never a guess.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use anyhow::{Context, Result, bail};

use crate::model::{Build, Git, Host, Kind, Report};

/// One reading of a running process.
#[derive(Debug, Clone)]
pub struct Sample {
    /// When the reading was taken.
    pub at: Instant,
    /// Resident set size.
    pub rss_bytes: u64,
    /// Proportional set size (Linux only).
    pub pss_bytes: Option<u64>,
    /// Physical footprint (macOS only).
    pub phys_footprint_bytes: Option<u64>,
    /// Thread count.
    pub threads: Option<u32>,
    /// Total CPU time used so far, in seconds.
    pub cpu_secs: Option<f64>,
    /// Cumulative voluntary context switches (Linux's stand-in for wakeups).
    pub ctxt_switches: Option<u64>,
    /// Idle wakeups per minute over the sampling tool's own interval (macOS).
    pub wakeups_per_min: Option<f64>,
}

// ---------------------------------------------------------------- parsers

/// Looks up `Key:   <n> kB` in /proc-style text and returns bytes.
pub(crate) fn kb_field(text: &str, key: &str) -> Option<u64> {
    let rest = text
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?;
    let mut parts = rest.split_whitespace();
    let n: u64 = parts.next()?.parse().ok()?;
    match parts.next() {
        Some("kB") => n.checked_mul(1024),
        None => Some(n),
        Some(_) => None,
    }
}

/// Looks up `Key:\t<n>` in /proc/<pid>/status.
fn plain_field(text: &str, key: &str) -> Option<u64> {
    let rest = text
        .lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))?;
    rest.split_whitespace().next()?.parse().ok()
}

/// What /proc/<pid>/status gives us.
#[derive(Debug, PartialEq, Eq)]
pub struct ProcStatus {
    /// `VmRSS` in bytes.
    pub rss_bytes: u64,
    /// `Threads`.
    pub threads: Option<u32>,
    /// `voluntary_ctxt_switches`.
    pub voluntary_ctxt: Option<u64>,
}

/// Parses /proc/<pid>/status. Needs at least `VmRSS`.
pub fn parse_proc_status(text: &str) -> Option<ProcStatus> {
    Some(ProcStatus {
        rss_bytes: kb_field(text, "VmRSS")?,
        threads: plain_field(text, "Threads").and_then(|n| u32::try_from(n).ok()),
        voluntary_ctxt: plain_field(text, "voluntary_ctxt_switches"),
    })
}

/// Parses `Pss` (bytes) from /proc/<pid>/smaps_rollup.
pub fn parse_smaps_pss(text: &str) -> Option<u64> {
    kb_field(text, "Pss")
}

/// Parses `utime + stime` (clock ticks) from /proc/<pid>/stat.
pub fn parse_proc_stat_ticks(text: &str) -> Option<u64> {
    // The command name is in parentheses and may contain spaces, so split after the last ')'.
    let rest = &text[text.rfind(')')? + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // `rest` starts at field 3 (state); utime and stime are fields 14 and 15.
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some(utime + stime)
}

/// Parses `ps -o rss=,time=` output into (rss bytes, cpu seconds).
pub fn parse_ps(text: &str) -> Option<(u64, f64)> {
    let mut parts = text.split_whitespace();
    let rss_kb: u64 = parts.next()?.parse().ok()?;
    let cpu = parse_ps_time(parts.next()?)?;
    Some((rss_kb.checked_mul(1024)?, cpu))
}

/// Parses ps's CPU time: `0:00.05`, `12:34.56`, `1:02:03` or `2-03:04:05`.
pub fn parse_ps_time(s: &str) -> Option<f64> {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, s),
    };
    let mut total = 0.0;
    for part in rest.split(':') {
        total = total * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86400.0 + total)
}

/// Parses the `phys_footprint:` line of `footprint -p <pid>` into bytes.
pub fn parse_footprint(text: &str) -> Option<u64> {
    let rest = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("phys_footprint:"))?;
    let mut parts = rest.split_whitespace();
    let n: f64 = parts.next()?.parse().ok()?;
    let unit: u64 = match parts.next()? {
        "B" => 1,
        "KB" => 1 << 10,
        "MB" => 1 << 20,
        "GB" => 1 << 30,
        _ => return None,
    };
    // Rounded: the tool prints a rounded figure, so fractions are not meaningful.
    Some((n * unit as f64).round() as u64)
}

/// Parses `top -l 2 -pid <pid> -stats pid,idlew,th` into (idle wakeups in the last interval,
/// threads) from the last data row for `pid`.
pub fn parse_top(text: &str, pid: u32) -> Option<(u64, u32)> {
    let row = text.lines().rev().find(|l| {
        l.split_whitespace()
            .next()
            .is_some_and(|f| f.parse::<u32>().ok() == Some(pid))
    })?;
    let mut cols = row.split_whitespace().skip(1);
    // Counts can carry a trailing `+` or `-` marker in top output, and in accumulative mode
    // the thread column can read `total/running`.
    let idlew = cols.next()?.trim_end_matches(['+', '-']).parse().ok()?;
    let th = cols.next()?.split('/').next()?;
    let threads = th.trim_end_matches(['+', '-']).parse().ok()?;
    Some((idlew, threads))
}

// ---------------------------------------------------------------- sampling

fn run_text(cmd: &mut Command) -> Option<String> {
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Clock ticks per second on Linux.
fn clk_tck() -> Option<f64> {
    run_text(Command::new("getconf").arg("CLK_TCK"))?
        .trim()
        .parse()
        .ok()
}

/// Takes one reading of `pid`. Fails only if the process is gone or RSS can't be read.
pub fn sample(pid: u32) -> Result<Sample> {
    if cfg!(target_os = "linux") {
        sample_linux(pid)
    } else {
        sample_macos(pid)
    }
}

fn sample_linux(pid: u32) -> Result<Sample> {
    let proc = PathBuf::from(format!("/proc/{pid}"));
    let status = std::fs::read_to_string(proc.join("status")).context("reading /proc status")?;
    let st = parse_proc_status(&status).context("no VmRSS in /proc status")?;
    let pss = std::fs::read_to_string(proc.join("smaps_rollup"))
        .ok()
        .and_then(|t| parse_smaps_pss(&t));
    let cpu_secs = std::fs::read_to_string(proc.join("stat"))
        .ok()
        .and_then(|t| parse_proc_stat_ticks(&t))
        .zip(clk_tck())
        .map(|(ticks, hz)| ticks as f64 / hz);
    Ok(Sample {
        at: Instant::now(),
        rss_bytes: st.rss_bytes,
        pss_bytes: pss,
        phys_footprint_bytes: None,
        threads: st.threads,
        cpu_secs,
        ctxt_switches: st.voluntary_ctxt,
        wakeups_per_min: None,
    })
}

fn sample_macos(pid: u32) -> Result<Sample> {
    let p = pid.to_string();
    let ps = run_text(Command::new("ps").args(["-o", "rss=,time=", "-p", &p]))
        .context("ps failed (process gone?)")?;
    let (rss_bytes, cpu) = parse_ps(&ps).context("cannot parse ps output")?;
    let phys =
        run_text(Command::new("footprint").args(["-p", &p])).and_then(|t| parse_footprint(&t));
    // `-c a` (accumulative) makes the second sample count events since top launched, about
    // one `-s` interval. top's default mode prints absolute counters since the process
    // started, which the old code scaled as if they were a per-second rate (card Q finding).
    let top = run_text(Command::new("top").args([
        "-c",
        "a",
        "-l",
        "2",
        "-s",
        "1",
        "-pid",
        &p,
        "-stats",
        "pid,idlew,th",
    ]))
    .and_then(|t| parse_top(&t, pid));
    Ok(Sample {
        at: Instant::now(),
        rss_bytes,
        pss_bytes: None,
        phys_footprint_bytes: phys,
        threads: top.map(|(_, th)| th),
        cpu_secs: Some(cpu),
        ctxt_switches: None,
        // The idlew column is a count over the 1 s interval above.
        wakeups_per_min: top.map(|(w, _)| w as f64 * 60.0),
    })
}

// ---------------------------------------------------------------- statistics

/// Nearest-rank percentile (`p` in 0..=100) of a non-empty slice.
pub fn percentile<T: Copy + PartialOrd>(values: &[T], p: f64) -> Option<T> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
    Some(v[rank.clamp(1, v.len()) - 1])
}

/// Parses `500ms`, `5s`, `10m` or `24h`.
pub fn parse_duration(s: &str) -> Result<std::time::Duration> {
    let s = s.trim();
    let split = s
        .find(|c: char| !c.is_ascii_digit())
        .with_context(|| format!("duration `{s}` needs a unit (ms, s, m or h)"))?;
    let (num, unit) = s.split_at(split);
    let n: u64 = num.parse().with_context(|| format!("bad duration `{s}`"))?;
    let d = match unit {
        "ms" => std::time::Duration::from_millis(n),
        "s" => std::time::Duration::from_secs(n),
        "m" => std::time::Duration::from_secs(n * 60),
        "h" => std::time::Duration::from_secs(n * 3600),
        _ => bail!("bad duration `{s}`: unit must be ms, s, m or h"),
    };
    Ok(d)
}

// ---------------------------------------------------------------- workspace, build, host

/// Where the workspace and its target directory are.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// The workspace root (holds `budgets.toml` and `bench/`).
    pub root: PathBuf,
    /// Cargo's target directory (respects `CARGO_TARGET_DIR`).
    pub target_dir: PathBuf,
}

fn cargo() -> std::ffi::OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// Asks `cargo metadata` where things are.
pub fn workspace() -> Result<Workspace> {
    let out = Command::new(cargo())
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .context("running cargo metadata")?;
    if !out.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let field = |k: &str| {
        v[k].as_str()
            .map(PathBuf::from)
            .with_context(|| format!("cargo metadata has no `{k}`"))
    };
    Ok(Workspace {
        root: field("workspace_root")?,
        target_dir: field("target_directory")?,
    })
}

/// How to build `lar`.
#[derive(Debug, Clone)]
pub struct BuildSpec {
    /// Target triple, if not the host's.
    pub target: Option<String>,
    /// Cargo profile.
    pub profile: String,
    /// Comma-separated features requested.
    pub features: Option<String>,
    /// Whether to pass `--no-default-features`.
    pub no_default_features: bool,
}

/// Builds `lar` and returns the path of the binary.
pub fn build_lar(ws: &Workspace, spec: &BuildSpec) -> Result<PathBuf> {
    let mut cmd = Command::new(cargo());
    cmd.args(["build", "-p", "lar", "--profile", &spec.profile]);
    if let Some(t) = &spec.target {
        cmd.args(["--target", t]);
    }
    if let Some(f) = &spec.features {
        cmd.args(["--features", f]);
    }
    if spec.no_default_features {
        cmd.arg("--no-default-features");
    }
    eprintln!("building lar ({})...", spec.profile);
    let status = cmd
        .current_dir(&ws.root)
        .status()
        .context("running cargo build")?;
    if !status.success() {
        bail!("cargo build failed");
    }
    Ok(binary_path(ws, spec))
}

/// `<target_dir>/[<target>/]<dir>/lar`, where `<dir>` is `debug` for the `dev` profile.
pub fn binary_path(ws: &Workspace, spec: &BuildSpec) -> PathBuf {
    let mut p = ws.target_dir.clone();
    if let Some(t) = &spec.target {
        p.push(t);
    }
    p.push(match spec.profile.as_str() {
        "dev" => "debug",
        other => other,
    });
    p.push("lar");
    p
}

/// The features actually enabled: `lar`'s defaults (unless disabled) plus those requested.
pub fn effective_features(ws: &Workspace, spec: &BuildSpec) -> Vec<String> {
    let mut out = Vec::new();
    if !spec.no_default_features {
        let manifest = std::fs::read_to_string(ws.root.join("crates/lar/Cargo.toml")).ok();
        let defaults = manifest
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| t.get("features")?.get("default")?.as_array().cloned());
        for d in defaults.into_iter().flatten() {
            if let Some(s) = d.as_str() {
                out.push(s.to_string());
            }
        }
    }
    for f in spec.features.iter().flat_map(|f| f.split(',')) {
        let f = f.trim();
        if !f.is_empty() && !out.iter().any(|o| o == f) {
            out.push(f.to_string());
        }
    }
    out
}

fn rustc_path() -> std::ffi::OsString {
    std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into())
}

/// The `Build` block for a report.
pub fn build_info(ws: &Workspace, spec: &BuildSpec) -> Build {
    let verbose = run_text(Command::new(rustc_path()).arg("-vV"));
    let rustc = verbose
        .as_deref()
        .and_then(|t| t.lines().next())
        .unwrap_or("unknown")
        .to_string();
    let target = spec.target.clone().unwrap_or_else(|| {
        verbose
            .as_deref()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("host: ")))
            .unwrap_or("unknown")
            .to_string()
    });
    Build {
        target,
        profile: spec.profile.clone(),
        features: effective_features(ws, spec),
        rustc,
    }
}

/// The `Git` block for a report.
pub fn git_info(ws: &Workspace) -> Git {
    let git = |args: &[&str]| run_text(Command::new("git").args(args).current_dir(&ws.root));
    Git {
        rev: git(&["rev-parse", "--short", "HEAD"])
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "unknown".into()),
        // Result files are written under bench/results/, so they must not make the tree dirty.
        dirty: git(&["status", "--porcelain", "--", ".", ":!bench/results"])
            .is_some_and(|s| !s.trim().is_empty()),
    }
}

/// Short host name.
pub fn host_name() -> String {
    run_text(Command::new("hostname").arg("-s"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// The `Host` block for a report.
pub fn host_info() -> Host {
    let (os, model, mem_bytes) = if cfg!(target_os = "macos") {
        let sysctl = |k: &str| run_text(Command::new("sysctl").args(["-n", k]));
        (
            run_text(Command::new("sw_vers").arg("-productVersion"))
                .map(|v| format!("macOS {}", v.trim()))
                .unwrap_or_else(|| "macOS".into()),
            sysctl("hw.model").map(|s| s.trim().to_string()),
            sysctl("hw.memsize").and_then(|s| s.trim().parse().ok()),
        )
    } else {
        let os_release = std::fs::read_to_string("/etc/os-release").ok();
        let os = os_release
            .as_deref()
            .and_then(parse_os_release)
            .unwrap_or_else(|| std::env::consts::OS.to_string());
        let model = std::fs::read_to_string("/proc/device-tree/model")
            .ok()
            .map(|s| s.trim_matches(['\0', '\n', ' ']).to_string())
            .filter(|s| !s.is_empty());
        let mem = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| kb_field(&t, "MemTotal"));
        (os, model, mem)
    };
    Host {
        name: host_name(),
        os,
        arch: std::env::consts::ARCH.to_string(),
        model,
        mem_bytes,
    }
}

/// `PRETTY_NAME` from /etc/os-release.
pub fn parse_os_release(text: &str) -> Option<String> {
    let v = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    Some(v.trim().trim_matches('"').to_string())
}

/// Takes the machine-wide measurement lock, blocking until it's free. The lock is held until
/// the file drops.
///
/// It lives in `/tmp`, not in the workspace, so agents measuring from different git worktrees
/// of this repo also take turns: two measurements at once would disturb each other's CPU and
/// startup numbers.
pub fn measure_lock(_ws: &Workspace) -> Result<std::fs::File> {
    let path = std::path::Path::new("/tmp/lar-measure.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    eprintln!("waiting for {}...", path.display());
    f.lock()
        .with_context(|| format!("locking {}", path.display()))?;
    Ok(f)
}

/// Where result files go: `XTASK_RESULTS_DIR` (used by tests) or `<root>/bench/results`.
pub fn results_dir(ws: &Workspace) -> PathBuf {
    std::env::var_os("XTASK_RESULTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| ws.root.join("bench/results"))
}

/// Builds a report skeleton for `kind` with everything but the measurement block filled in.
pub fn new_report(ws: &Workspace, kind: Kind, spec: &BuildSpec) -> Report {
    let now = jiff::Timestamp::from_second(jiff::Timestamp::now().as_second())
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    Report {
        schema: 1,
        kind,
        git: git_info(ws),
        date: now.to_string(),
        host: host_info(),
        build: build_info(ws, spec),
        size: None,
        idle: None,
        startup: None,
    }
}

/// Writes `<date>-<host>-<target>-<profile>-<kind>.json` and returns its path.
pub fn write_report(ws: &Workspace, report: &Report) -> Result<PathBuf> {
    let dir = results_dir(ws);
    std::fs::create_dir_all(&dir)?;
    let kind = match report.kind {
        Kind::Size => "size",
        Kind::Idle => "idle",
        Kind::Startup => "startup",
    };
    // Colons are awkward in file names, so the name uses the compact form of the date.
    let date: String = report
        .date
        .chars()
        .filter(|c| !matches!(c, '-' | ':'))
        .collect();
    let name = format!(
        "{date}-{}-{}-{}-{kind}.json",
        report.host.name, report.build.target, report.build.profile
    );
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_string_pretty(report)? + "\n")?;
    eprintln!("wrote {}", path.display());
    Ok(path)
}

/// Renders an optional number for a table.
pub fn show<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map_or_else(|| "null".into(), |v| v.to_string())
}

/// Size of a file, for callers that don't want to import `fs`.
pub fn file_len(p: &Path) -> Result<u64> {
    Ok(std::fs::metadata(p)
        .with_context(|| format!("stat {}", p.display()))?
        .len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUS: &str = include_str!("../tests/fixtures/linux-status.txt");
    const SMAPS: &str = include_str!("../tests/fixtures/linux-smaps_rollup.txt");
    const STAT: &str = include_str!("../tests/fixtures/linux-stat.txt");
    const STAT_SPACES: &str = include_str!("../tests/fixtures/linux-stat-spaces.txt");
    const PS: &str = include_str!("../tests/fixtures/macos-ps.txt");
    const FOOTPRINT: &str = include_str!("../tests/fixtures/macos-footprint.txt");
    const TOP: &str = include_str!("../tests/fixtures/macos-top.txt");

    #[test]
    fn linux_status() {
        let s = parse_proc_status(STATUS).unwrap();
        assert_eq!(s.rss_bytes, 6912 * 1024);
        assert_eq!(s.threads, Some(3));
        assert_eq!(s.voluntary_ctxt, Some(1523));
        assert_eq!(parse_proc_status("Name:\tx\n"), None);
    }

    #[test]
    fn linux_pss_and_ticks() {
        assert_eq!(parse_smaps_pss(SMAPS), Some(5120 * 1024));
        assert_eq!(parse_smaps_pss("Rss: 1 kB\n"), None);
        assert_eq!(parse_proc_stat_ticks(STAT), Some(48));
        // A command name with spaces must not shift the fields.
        assert_eq!(parse_proc_stat_ticks(STAT_SPACES), Some(7));
        assert_eq!(parse_proc_stat_ticks("garbage"), None);
    }

    #[test]
    fn macos_ps() {
        let (rss, cpu) = parse_ps(PS).unwrap();
        assert!(rss > 0 && rss % 1024 == 0);
        assert_eq!(cpu, 0.0);
        assert_eq!(parse_ps("  1072   0:01.50\n"), Some((1072 * 1024, 1.5)));
        assert_eq!(parse_ps(""), None);
    }

    #[test]
    fn ps_time_formats() {
        assert_eq!(parse_ps_time("0:00.05"), Some(0.05));
        assert_eq!(parse_ps_time("12:34.50"), Some(754.5));
        assert_eq!(parse_ps_time("1:02:03"), Some(3723.0));
        assert_eq!(parse_ps_time("2-00:00:01"), Some(172801.0));
        assert_eq!(parse_ps_time("n/a"), None);
    }

    #[test]
    fn macos_footprint() {
        // The fixture says `phys_footprint: <n> KB`.
        let bytes = parse_footprint(FOOTPRINT).unwrap();
        assert!(bytes >= 1024);
        assert_eq!(parse_footprint("  phys_footprint: 12 MB\n"), Some(12 << 20));
        assert_eq!(parse_footprint("  phys_footprint: 1.5 GB\n"), Some(3 << 29));
        assert_eq!(parse_footprint("phys_footprint: 5 parsecs"), None);
        assert_eq!(parse_footprint("nothing here"), None);
    }

    #[test]
    fn macos_top() {
        let pid = TOP
            .lines()
            .rev()
            .find_map(|l| l.split_whitespace().next()?.parse::<u32>().ok())
            .unwrap();
        let (w, th) = parse_top(TOP, pid).unwrap();
        assert_eq!((w, th), (0, 1));
        assert_eq!(parse_top(TOP, pid + 1), None);
        assert_eq!(parse_top("PID    IDLEW #TH\n7  12+ 4\n", 7), Some((12, 4)));
        assert_eq!(parse_top("PID IDLEW #TH\n7 0 4/2\n", 7), Some((0, 4)));
    }

    #[test]
    fn durations() {
        use std::time::Duration;
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("5s").unwrap(), Duration::from_secs(5));
        assert_eq!(parse_duration("10m").unwrap(), Duration::from_secs(600));
        assert_eq!(parse_duration("24h").unwrap(), Duration::from_secs(86400));
        assert!(parse_duration("10").is_err());
        assert!(parse_duration("s").is_err());
        assert!(parse_duration("5d").is_err());
    }

    #[test]
    fn percentiles() {
        assert_eq!(percentile(&[3u64, 1, 2], 50.0), Some(2));
        assert_eq!(percentile(&[1u64, 2, 3, 4], 50.0), Some(2));
        assert_eq!(percentile(&[1.0f64, 2.0, 3.0, 4.0, 5.0], 95.0), Some(5.0));
        assert_eq!(percentile::<u64>(&[], 50.0), None);
    }

    #[test]
    fn os_release() {
        let t = "NAME=\"Debian\"\nPRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\n";
        assert_eq!(
            parse_os_release(t).unwrap(),
            "Debian GNU/Linux 12 (bookworm)"
        );
    }

    #[test]
    fn binary_path_layout() {
        let ws = Workspace {
            root: "/w".into(),
            target_dir: "/t".into(),
        };
        let mut spec = BuildSpec {
            target: None,
            profile: "dev".into(),
            features: None,
            no_default_features: false,
        };
        assert_eq!(binary_path(&ws, &spec), Path::new("/t/debug/lar"));
        spec.profile = "release".into();
        spec.target = Some("aarch64-unknown-linux-musl".into());
        assert_eq!(
            binary_path(&ws, &spec),
            Path::new("/t/aarch64-unknown-linux-musl/release/lar")
        );
    }
}
