//! Running the harness on a remote host (a Raspberry Pi) over ssh.
//!
//! Flow: cross-build, copy the binary, config and `xtask/remote/sample.sh` to `~/lar-bench/`,
//! run the script over ssh, and parse its output. The script prints raw `/proc` text in
//! delimited blocks; this file parses them with the same functions the local sampler uses.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::cross;
use crate::model::{Host, Idle, Kind, Startup};
use crate::sample::{self, BuildSpec, Sample};

/// Used when `--target` is not given: a Pi 5 on Raspberry Pi OS Bookworm (glibc 2.36).
const DEFAULT_TARGET: &str = "aarch64-unknown-linux-gnu.2.36";
/// Directory on the host, relative to its home.
const REMOTE_DIR: &str = "lar-bench";

// ---------------------------------------------------------------- commands

/// Rejects aliases that ssh or scp would read as options.
fn check_host(host: &str) -> Result<()> {
    if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
        bail!("bad --host `{host}`: expected an ssh alias or user@host");
    }
    Ok(())
}

/// Arguments for `ssh` running `remote_cmd` on `host`.
pub fn ssh_args(host: &str, remote_cmd: &str) -> Vec<String> {
    [
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        host,
        remote_cmd,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Arguments for `scp` copying `local` to `~/<remote_rel>` on `host`.
pub fn scp_args(host: &str, local: &Path, remote_rel: &str, recursive: bool) -> Vec<String> {
    let mut a = vec!["-q".to_string()];
    if recursive {
        a.push("-r".into());
    }
    a.extend(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "--"].map(String::from));
    a.push(local.display().to_string());
    a.push(format!("{host}:{remote_rel}"));
    a
}

/// The remote command for an idle run (all times in whole seconds).
pub fn idle_cmd(duration_s: u64, warmup_s: u64, interval_s: u64) -> String {
    format!("sh {REMOTE_DIR}/sample.sh idle {duration_s} {warmup_s} {interval_s}")
}

/// The remote command for a startup run.
pub fn startup_cmd(runs: u32) -> String {
    format!("sh {REMOTE_DIR}/sample.sh startup {runs}")
}

fn ssh_capture(host: &str, cmd: &str) -> Result<String> {
    let out = Command::new("ssh")
        .args(ssh_args(host, cmd))
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("running ssh")?;
    if !out.status.success() {
        bail!("`ssh {host} {cmd}` failed with {}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn scp(host: &str, local: &Path, remote_rel: &str, recursive: bool) -> Result<()> {
    let status = Command::new("scp")
        .args(scp_args(host, local, remote_rel, recursive))
        .status()
        .context("running scp")?;
    if !status.success() {
        bail!("scp of {} to {host} failed with {status}", local.display());
    }
    Ok(())
}

/// Copies the script, then kills any leftover `lar` (so the binary can be replaced), then
/// copies the binary and a fresh config.
fn deploy(ws: &sample::Workspace, host: &str, bin: &Path, config: &Path) -> Result<()> {
    let script = ws.root.join("xtask/remote/sample.sh");
    if !script.is_file() {
        bail!("{} is missing", script.display());
    }
    if !config.is_dir() {
        bail!("--config {} is not a directory", config.display());
    }
    ssh_capture(host, &format!("mkdir -p {REMOTE_DIR}"))?;
    scp(host, &script, &format!("{REMOTE_DIR}/sample.sh"), false)?;
    ssh_capture(host, &format!("sh {REMOTE_DIR}/sample.sh cleanup"))?;
    ssh_capture(
        host,
        &format!("rm -rf {REMOTE_DIR}/config {REMOTE_DIR}/lar"),
    )?;
    scp(host, bin, &format!("{REMOTE_DIR}/lar"), false)?;
    scp(host, config, &format!("{REMOTE_DIR}/config"), true)?;
    Ok(())
}

// ---------------------------------------------------------------- block parsing

/// One `@@@ BEGIN name k=v ...` / `@@@ END` block of `sample.sh` output.
#[derive(Debug, PartialEq, Eq)]
pub struct Block {
    /// The block name (`status`, `run`, ...).
    pub name: String,
    /// The `key=value` attributes on the BEGIN line.
    pub attrs: HashMap<String, String>,
    /// The raw text between BEGIN and END.
    pub body: String,
}

impl Block {
    fn attr_u64(&self, key: &str) -> Result<u64> {
        self.attrs
            .get(key)
            .and_then(|v| v.parse().ok())
            .with_context(|| format!("block `{}` has no numeric `{key}`", self.name))
    }
}

/// Splits `sample.sh` output into blocks. Text outside blocks is ignored.
pub fn parse_blocks(text: &str) -> Result<Vec<Block>> {
    let mut blocks = Vec::new();
    let mut cur: Option<Block> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("@@@ BEGIN ") {
            if cur.is_some() {
                bail!("nested BEGIN: {line:?}");
            }
            let mut words = rest.split_whitespace();
            let name = words.next().context("BEGIN without a name")?.to_string();
            let attrs = words
                .filter_map(|w| w.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            cur = Some(Block {
                name,
                attrs,
                body: String::new(),
            });
        } else if line == "@@@ END" {
            blocks.push(cur.take().context("END without BEGIN")?);
        } else if let Some(b) = cur.as_mut() {
            b.body.push_str(line);
            b.body.push('\n');
        }
    }
    if let Some(b) = cur {
        bail!("block `{}` was never closed (output cut off?)", b.name);
    }
    Ok(blocks)
}

/// Builds the report's `Host` from `sample.sh info` output.
pub fn parse_host_info(alias: &str, text: &str) -> Result<Host> {
    let blocks = parse_blocks(text)?;
    let body = |n: &str| blocks.iter().find(|b| b.name == n).map(|b| b.body.as_str());
    let kv = |key: &str| {
        body("uname")?
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().to_string())
    };
    let os = body("os-release")
        .and_then(sample::parse_os_release)
        .unwrap_or_else(|| "Linux".into());
    let os = match kv("kernel") {
        Some(k) => format!("{os}, kernel {k}"),
        None => os,
    };
    Ok(Host {
        name: alias.to_string(),
        os,
        arch: kv("arch").unwrap_or_else(|| "unknown".into()),
        model: body("model")
            .map(|s| s.trim_matches(['\0', '\n', ' ']).to_string())
            .filter(|s| !s.is_empty()),
        mem_bytes: body("meminfo").and_then(|t| sample::kb_field(t, "MemTotal")),
    })
}

/// Turns the `status`/`smaps_rollup`/`stat` blocks into samples, ordered by time.
pub fn parse_samples(blocks: &[Block]) -> Result<Vec<Sample>> {
    let clk_tck: f64 = blocks
        .iter()
        .find(|b| b.name == "clk_tck")
        .and_then(|b| b.body.trim().parse().ok())
        .filter(|hz: &f64| *hz > 0.0)
        .context("no clk_tck block")?;

    #[derive(Default)]
    struct Parts<'a> {
        status: Option<&'a str>,
        smaps: Option<&'a str>,
        stat: Option<&'a str>,
    }
    let mut by_t: BTreeMap<u64, Parts> = BTreeMap::new();
    for b in blocks {
        let slot = match b.name.as_str() {
            "status" | "smaps_rollup" | "stat" => b.attr_u64("t")?,
            _ => continue,
        };
        let p = by_t.entry(slot).or_default();
        match b.name.as_str() {
            "status" => p.status = Some(&b.body),
            "smaps_rollup" => p.smaps = Some(&b.body),
            _ => p.stat = Some(&b.body),
        }
    }
    let t_min = *by_t.keys().next().context("no samples in the output")?;
    let base = Instant::now();
    by_t.into_iter()
        .map(|(t, p)| {
            let st = p
                .status
                .and_then(sample::parse_proc_status)
                .with_context(|| format!("sample t={t}: no usable /proc status (VmRSS)"))?;
            Ok(Sample {
                at: base + Duration::from_nanos(t - t_min),
                rss_bytes: st.rss_bytes,
                pss_bytes: p.smaps.and_then(sample::parse_smaps_pss),
                phys_footprint_bytes: None,
                threads: st.threads,
                cpu_secs: p
                    .stat
                    .and_then(sample::parse_proc_stat_ticks)
                    .map(|ticks| ticks as f64 / clk_tck),
                ctxt_switches: st.voluntary_ctxt,
                wakeups_per_min: None,
            })
        })
        .collect()
}

/// Shutdown time in ms from the `shutdown` block.
pub fn parse_shutdown_ms(blocks: &[Block]) -> Result<u64> {
    let b = blocks
        .iter()
        .find(|b| b.name == "shutdown")
        .context("no shutdown block (the run did not finish)")?;
    let status = b.attr_u64("status")?;
    if status == 137 {
        bail!("lar did not exit within 10 s of SIGTERM and was killed");
    }
    if status != 0 {
        eprintln!("warning: lar exited with status {status} after SIGTERM");
    }
    Ok(b.attr_u64("t1")?.saturating_sub(b.attr_u64("t0")?) / 1_000_000)
}

/// Reduces idle output to the `idle` block.
pub fn parse_idle(text: &str) -> Result<Idle> {
    let blocks = parse_blocks(text)?;
    let samples = parse_samples(&blocks)?;
    let mut idle = crate::idle::summarize(&samples).context("no samples were taken")?;
    idle.shutdown_ms = parse_shutdown_ms(&blocks)?;
    Ok(idle)
}

/// Reduces startup output to the `startup` block.
pub fn parse_startup(text: &str) -> Result<Startup> {
    let mut ready = Vec::new();
    let mut wall = Vec::new();
    for b in parse_blocks(text)?.iter().filter(|b| b.name == "run") {
        let n = b.attr_u64("n")?;
        let status = b.attr_u64("status")?;
        if status != 0 {
            bail!("run {n}: lar exited with status {status}");
        }
        ready.push(
            crate::startup::parse_ready(&b.body)
                .with_context(|| format!("run {n}: no READY line in {:?}", b.body))?,
        );
        wall.push(b.attr_u64("t1")?.saturating_sub(b.attr_u64("t0")?) as f64 / 1e6);
    }
    if ready.is_empty() {
        bail!("no runs in the output");
    }
    Ok(Startup {
        runs: ready.len() as u32,
        ready_ms_p50: sample::percentile(&ready, 50.0).unwrap_or(0.0),
        ready_ms_p95: sample::percentile(&ready, 95.0).unwrap_or(0.0),
        wall_ms_p50: sample::percentile(&wall, 50.0).unwrap_or(0.0),
    })
}

// ---------------------------------------------------------------- entry points

struct Prepared {
    ws: sample::Workspace,
    spec: BuildSpec,
    host: Host,
    _lock: std::fs::File,
}

fn prepare(
    host: &str,
    config: &Path,
    target: Option<&str>,
    profile: &str,
    features: Option<&str>,
) -> Result<Prepared> {
    check_host(host)?;
    let ws = sample::workspace()?;
    let target = cross::parse_target(target.unwrap_or(DEFAULT_TARGET))?;
    let (bin, spec) = cross::build(&ws, &target, profile, features)?;
    let lock = sample::measure_lock(&ws)?;
    eprintln!("copying to {host}:~/{REMOTE_DIR}...");
    deploy(&ws, host, &bin, config)?;
    let info = ssh_capture(host, &format!("sh {REMOTE_DIR}/sample.sh info"))?;
    Ok(Prepared {
        host: parse_host_info(host, &info)?,
        ws,
        spec,
        _lock: lock,
    })
}

/// `cargo xtask idle --host <alias>`.
pub fn idle(args: &crate::IdleArgs) -> Result<()> {
    let host = args.host.as_deref().context("--host is required")?;
    let secs = |s: &str| sample::parse_duration(s).map(|d| d.as_secs());
    let (duration, warmup, interval) = (
        secs(&args.duration)?,
        secs(&args.warmup)?,
        secs(&args.interval)?,
    );
    if interval == 0 {
        bail!("--interval must be at least 1s for remote runs");
    }
    let p = prepare(
        host,
        &args.config,
        args.target.as_deref(),
        &args.profile,
        args.features.as_deref(),
    )?;
    eprintln!("running on {host} (about {} s)...", duration + warmup);
    let out = ssh_capture(host, &idle_cmd(duration, warmup, interval))?;
    let idle = parse_idle(&out)?;

    let mut report = sample::new_report(&p.ws, Kind::Idle, &p.spec);
    report.host = p.host;
    report.idle = Some(idle.clone());
    sample::write_report(&p.ws, &report)?;
    crate::idle::print_table(&idle);
    Ok(())
}

/// `cargo xtask startup --host <alias>`.
pub fn startup(args: &crate::StartupArgs) -> Result<()> {
    let host = args.host.as_deref().context("--host is required")?;
    if args.runs == 0 {
        bail!("--runs must be at least 1");
    }
    let p = prepare(
        host,
        &args.config,
        args.target.as_deref(),
        &args.profile,
        args.features.as_deref(),
    )?;
    let out = ssh_capture(host, &startup_cmd(args.runs))?;
    let startup = parse_startup(&out)?;

    let mut report = sample::new_report(&p.ws, Kind::Startup, &p.spec);
    report.host = p.host;
    report.startup = Some(startup.clone());
    sample::write_report(&p.ws, &report)?;

    println!("| metric | value |\n|---|---|");
    println!("| runs | {} |", startup.runs);
    println!("| READY p50 | {:.1} ms |", startup.ready_ms_p50);
    println!("| READY p95 | {:.1} ms |", startup.ready_ms_p95);
    println!("| wall p50 | {:.1} ms |", startup.wall_ms_p50);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = include_str!("../tests/fixtures/remote-info.txt");
    const IDLE: &str = include_str!("../tests/fixtures/remote-idle.txt");
    const STARTUP: &str = include_str!("../tests/fixtures/remote-startup.txt");

    #[test]
    fn host_info_from_fixture() {
        let h = parse_host_info("pi", INFO).unwrap();
        assert_eq!(h.name, "pi");
        assert_eq!(
            h.os,
            "Debian GNU/Linux 12 (bookworm), kernel 6.6.31+rpt-rpi-2712"
        );
        assert_eq!(h.arch, "aarch64");
        assert_eq!(h.model.as_deref(), Some("Raspberry Pi 5 Model B Rev 1.0"));
        assert_eq!(h.mem_bytes, Some(8190976 * 1024));
    }

    #[test]
    fn idle_from_fixture() {
        let i = parse_idle(IDLE).unwrap();
        assert_eq!(i.duration_s, 60);
        assert_eq!(
            (i.rss_bytes.p50, i.rss_bytes.max, i.rss_bytes.last),
            (7168 * 1024, 7168 * 1024, 7168 * 1024)
        );
        assert_eq!(i.pss_bytes, Some(5376 * 1024));
        assert_eq!(i.phys_footprint_bytes, None);
        assert_eq!(i.threads, 4);
        // ticks 40 -> 42 at 100 Hz over 60 s.
        assert!((i.cpu_pct_of_one_core - 0.02 / 60.0 * 100.0).abs() < 1e-9);
        // 60 context switches in 60 s.
        assert_eq!(i.wakeups_per_min, Some(60.0));
        assert_eq!(i.shutdown_ms, 12);
    }

    #[test]
    fn startup_from_fixture() {
        let s = parse_startup(STARTUP).unwrap();
        assert_eq!(s.runs, 4);
        assert_eq!(s.ready_ms_p50, 40.0);
        assert_eq!(s.ready_ms_p95, 60.0);
        assert_eq!(s.wall_ms_p50, 60.0);
    }

    #[test]
    fn truncated_output_is_an_error() {
        let cut = &IDLE[..IDLE.len() - 40];
        assert!(parse_idle(cut).is_err());
        assert!(parse_idle("").is_err());
        assert!(parse_blocks("@@@ END\n").is_err());
    }

    #[test]
    fn failed_runs_and_hung_shutdown_are_errors() {
        let bad = STARTUP.replace("t1=5000060000000 status=0", "t1=5000060000000 status=1");
        assert!(parse_startup(&bad).is_err());
        let killed = IDLE.replace("status=0", "status=137");
        assert!(parse_idle(&killed).is_err());
    }

    #[test]
    fn ssh_and_scp_command_lines() {
        let a = ssh_args("pi@raspberrypi", "sh lar-bench/sample.sh info");
        assert_eq!(a[..4], ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        assert_eq!(a[4..], ["pi@raspberrypi", "sh lar-bench/sample.sh info"]);

        let a = scp_args("pi", Path::new("/t/lar"), "lar-bench/lar", false);
        assert_eq!(a.last().unwrap(), "pi:lar-bench/lar");
        assert!(!a.contains(&"-r".to_string()));
        let sep = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[sep + 1], "/t/lar");
        assert!(scp_args("pi", Path::new("cfg"), "lar-bench/config", true).contains(&"-r".into()));
    }

    #[test]
    fn remote_commands() {
        assert_eq!(
            idle_cmd(600, 60, 30),
            "sh lar-bench/sample.sh idle 600 60 30"
        );
        assert_eq!(startup_cmd(20), "sh lar-bench/sample.sh startup 20");
    }

    #[test]
    fn hostile_aliases_are_rejected() {
        assert!(check_host("pi").is_ok());
        assert!(check_host("jim@10.0.0.5").is_ok());
        for bad in ["", "-oProxyCommand=x", "a b"] {
            assert!(check_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn script_exists_and_is_posix_sh() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("remote/sample.sh");
        let text = std::fs::read_to_string(p).unwrap();
        assert!(text.starts_with("#!/bin/sh\n"));
        assert!(!text.contains("[["));
    }
}
