//! `cargo xtask idle`: memory, CPU and wakeups of a running `lar serve`, sampled from outside.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::model::{Idle, Kind, Rss};
use crate::sample::{self, BuildSpec, Sample};

/// How long `lar` gets to print READY.
const READY_TIMEOUT: Duration = Duration::from_secs(60);
/// How long `lar` gets to exit after SIGTERM (main plan: 5 s; doubled before we call it hung).
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);

/// Runs the command.
pub fn run(args: &crate::IdleArgs) -> Result<()> {
    if args.host.is_some() {
        return crate::remote::idle(args);
    }
    let duration = sample::parse_duration(&args.duration)?;
    let warmup = sample::parse_duration(&args.warmup)?;
    let interval = sample::parse_duration(&args.interval)?;
    if interval.is_zero() {
        bail!("--interval must be above zero");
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

    let mut cmd = Command::new(&bin);
    cmd.arg("serve").arg("--config").arg(&args.config);
    let run = run_child(cmd, duration, warmup, interval);
    if let Err(e) = &run {
        eprintln!("error: {e:#}");
    }
    let run = run?;

    let mut idle = summarize(&run.samples).context("no samples were taken")?;
    idle.shutdown_ms = run.shutdown_ms;
    let mut report = sample::new_report(&ws, Kind::Idle, &spec);
    report.idle = Some(idle.clone());
    let json = sample::write_report(&ws, &report)?;
    let csv = json.with_extension("samples.csv");
    std::fs::write(&csv, samples_csv(&run.samples))?;
    let log = json.with_extension("stderr.log");
    std::fs::write(&log, &run.stderr)?;
    eprintln!("wrote {}\nwrote {}", csv.display(), log.display());
    print_table(&idle);
    Ok(())
}

/// Everything one run of the child produced.
struct Run {
    samples: Vec<Sample>,
    shutdown_ms: u64,
    /// The child's stderr, captured whole.
    stderr: Vec<u8>,
}

/// Starts `cmd` (stdout and stderr piped), waits for READY, samples it, then stops it with
/// SIGTERM. On failure the captured stderr is printed so the cause isn't lost.
fn run_child(
    mut cmd: Command,
    duration: Duration,
    warmup: Duration,
    interval: Duration,
) -> Result<Run> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting {cmd:?}"))?;
    let err_pipe = child.stderr.take().context("no stderr pipe")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut { err_pipe }, &mut buf);
        buf
    });
    let outcome = measure(&mut child, duration, warmup, interval);
    let shutdown = match &outcome {
        Ok(_) => terminate(&mut child),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Ok(0)
        }
    };
    let stderr = reader.join().unwrap_or_default();
    let (samples, shutdown_ms) = match (outcome, shutdown) {
        (Ok(s), Ok(ms)) => (s, ms),
        (Err(e), _) | (_, Err(e)) => {
            if !stderr.is_empty() {
                eprintln!("lar stderr:\n{}", String::from_utf8_lossy(&stderr));
            }
            return Err(e);
        }
    };
    Ok(Run {
        samples,
        shutdown_ms,
        stderr,
    })
}

/// One CSV row per sample: seconds since the first sample, RSS, CPU over the previous
/// interval (empty on the first row), threads, wakeups per minute (empty if unmeasured).
fn samples_csv(samples: &[Sample]) -> String {
    let mut out = String::from("t_s,rss_bytes,cpu_pct,threads,wakeups\n");
    let Some(first) = samples.first() else {
        return out;
    };
    for (i, s) in samples.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| &samples[j]);
        let dt = prev.map_or(0.0, |p| s.at.duration_since(p.at).as_secs_f64());
        let cpu = match (prev.and_then(|p| p.cpu_secs), s.cpu_secs) {
            (Some(a), Some(b)) if dt > 0.0 => format!("{:.4}", (b - a).max(0.0) / dt * 100.0),
            _ => String::new(),
        };
        let wake = match (prev.and_then(|p| p.ctxt_switches), s.ctxt_switches) {
            (Some(a), Some(b)) if dt > 0.0 => Some(b.saturating_sub(a) as f64 / dt * 60.0),
            _ => s.wakeups_per_min,
        };
        let cell = |v: Option<String>| v.unwrap_or_default();
        out.push_str(&format!(
            "{:.3},{},{},{},{}\n",
            s.at.duration_since(first.at).as_secs_f64(),
            s.rss_bytes,
            cpu,
            cell(s.threads.map(|t| t.to_string())),
            cell(wake.map(|w| format!("{w:.1}"))),
        ));
    }
    out
}

/// Waits for READY, warms up, then samples until the duration is up.
fn measure(
    child: &mut Child,
    duration: Duration,
    warmup: Duration,
    interval: Duration,
) -> Result<Vec<Sample>> {
    let stdout = child.stdout.take().context("no stdout pipe")?;
    wait_for_ready(stdout)?;
    let pid = child.id();
    std::thread::sleep(warmup);

    let count = (duration.as_millis() / interval.as_millis()) as u32 + 1;
    let start = Instant::now();
    let mut samples = Vec::new();
    for k in 0..count {
        let due = start + interval * k;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        if let Some(status) = child.try_wait()? {
            bail!("lar exited during sampling: {status}");
        }
        samples.push(sample::sample(pid)?);
    }
    Ok(samples)
}

/// Reads stdout until a `READY <ms>` line arrives. The reader thread keeps draining afterwards
/// so `lar` never blocks on a full pipe.
fn wait_for_ready(stdout: std::process::ChildStdout) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut sent = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !sent && line.starts_with("READY ") {
                let _ = tx.send(());
                sent = true;
            }
        }
    });
    // The reader thread drops `tx` when stdout closes, so a `lar` that exits early (for
    // example on a config error) is reported at once instead of after the timeout.
    rx.recv_timeout(READY_TIMEOUT).map_err(|e| match e {
        mpsc::RecvTimeoutError::Timeout => {
            anyhow::anyhow!("lar did not print READY within {READY_TIMEOUT:?}")
        }
        mpsc::RecvTimeoutError::Disconnected => {
            anyhow::anyhow!("lar exited before printing READY (see its stderr above)")
        }
    })
}

/// Sends SIGTERM and returns how many milliseconds the process took to exit.
fn terminate(child: &mut Child) -> Result<u64> {
    let t0 = Instant::now();
    let status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .context("running kill")?;
    if !status.success() {
        bail!("kill -TERM failed");
    }
    loop {
        if let Some(st) = child.try_wait()? {
            if !st.success() {
                eprintln!("warning: lar exited with {st} after SIGTERM");
            }
            return Ok(t0.elapsed().as_millis() as u64);
        }
        if t0.elapsed() > SHUTDOWN_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("lar did not exit within {SHUTDOWN_TIMEOUT:?} of SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Reduces the samples to the `idle` block (`shutdown_ms` is filled in by the caller).
pub(crate) fn summarize(samples: &[Sample]) -> Option<Idle> {
    let first = samples.first()?;
    let last = samples.last()?;
    let rss: Vec<u64> = samples.iter().map(|s| s.rss_bytes).collect();
    let elapsed = last.at.duration_since(first.at).as_secs_f64();
    let median = |vals: Vec<u64>| sample::percentile(&vals, 50.0);

    let cpu = match (first.cpu_secs, last.cpu_secs) {
        (Some(a), Some(b)) if elapsed > 0.0 => (b - a).max(0.0) / elapsed * 100.0,
        _ => 0.0,
    };
    // Linux counts context switches; macOS reports a rate per sample. Neither: null.
    let wakeups = match (first.ctxt_switches, last.ctxt_switches) {
        (Some(a), Some(b)) if elapsed > 0.0 => Some(b.saturating_sub(a) as f64 / elapsed * 60.0),
        _ => {
            let rates: Vec<f64> = samples.iter().filter_map(|s| s.wakeups_per_min).collect();
            (!rates.is_empty()).then(|| rates.iter().sum::<f64>() / rates.len() as f64)
        }
    };
    Some(Idle {
        duration_s: elapsed.round() as u64,
        rss_bytes: Rss {
            p50: median(rss.clone())?,
            max: *rss.iter().max()?,
            last: last.rss_bytes,
        },
        pss_bytes: median(samples.iter().filter_map(|s| s.pss_bytes).collect()),
        phys_footprint_bytes: median(
            samples
                .iter()
                .filter_map(|s| s.phys_footprint_bytes)
                .collect(),
        ),
        cpu_pct_of_one_core: cpu,
        threads: samples.iter().filter_map(|s| s.threads).max().unwrap_or(0),
        wakeups_per_min: wakeups,
        shutdown_ms: 0,
    })
}

pub(crate) fn print_table(i: &Idle) {
    println!("| metric | value |\n|---|---|");
    println!("| duration | {} s |", i.duration_s);
    println!(
        "| rss p50 / max / last | {} / {} / {} bytes |",
        i.rss_bytes.p50, i.rss_bytes.max, i.rss_bytes.last
    );
    println!("| pss | {} |", sample::show(i.pss_bytes));
    println!(
        "| phys_footprint | {} |",
        sample::show(i.phys_footprint_bytes)
    );
    println!("| cpu | {:.3} % of one core |", i.cpu_pct_of_one_core);
    println!("| threads | {} |", i.threads);
    println!(
        "| wakeups | {} per min |",
        sample::show(i.wakeups_per_min.map(|w| format!("{w:.1}")))
    );
    println!("| shutdown | {} ms |", i.shutdown_ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t0: Instant, secs: u64, rss: u64, cpu: f64) -> Sample {
        Sample {
            at: t0 + Duration::from_secs(secs),
            rss_bytes: rss,
            pss_bytes: None,
            phys_footprint_bytes: Some(rss / 2),
            threads: Some(2),
            cpu_secs: Some(cpu),
            ctxt_switches: None,
            wakeups_per_min: Some(30.0),
        }
    }

    #[test]
    fn csv_columns_and_rows() {
        let t0 = Instant::now();
        let samples = [s(t0, 0, 100, 1.0), s(t0, 10, 300, 1.1), s(t0, 20, 200, 1.2)];
        let csv = samples_csv(&samples);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "t_s,rss_bytes,cpu_pct,threads,wakeups");
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[1], "0.000,100,,2,30.0");
        assert_eq!(lines[2], "10.000,300,1.0000,2,30.0");
        assert!(lines.iter().all(|l| l.split(',').count() == 5));
        assert_eq!(samples_csv(&[]).lines().count(), 1);
    }

    #[test]
    fn stub_child_is_sampled_and_stderr_captured() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo READY 0; echo stub-oops >&2; exec sleep 60"]);
        let run = run_child(
            cmd,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_millis(500),
        )
        .unwrap();
        assert_eq!(run.samples.len(), 3);
        assert_eq!(String::from_utf8_lossy(&run.stderr), "stub-oops\n");
        let csv = samples_csv(&run.samples);
        assert_eq!(csv.lines().count(), 4);
    }

    #[test]
    fn early_exit_is_an_error() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo boom >&2; exit 3"]);
        let r = run_child(
            cmd,
            Duration::from_secs(1),
            Duration::ZERO,
            Duration::from_secs(1),
        );
        assert!(r.is_err());
    }

    #[test]
    fn summary_math() {
        let t0 = Instant::now();
        let samples = [s(t0, 0, 100, 1.0), s(t0, 10, 300, 1.1), s(t0, 20, 200, 1.2)];
        let i = summarize(&samples).unwrap();
        assert_eq!(i.duration_s, 20);
        assert_eq!(
            (i.rss_bytes.p50, i.rss_bytes.max, i.rss_bytes.last),
            (200, 300, 200)
        );
        assert!((i.cpu_pct_of_one_core - 1.0).abs() < 1e-9);
        assert_eq!(i.pss_bytes, None);
        assert_eq!(i.phys_footprint_bytes, Some(100));
        assert_eq!(i.threads, 2);
        assert_eq!(i.wakeups_per_min, Some(30.0));
    }

    #[test]
    fn linux_wakeups_come_from_context_switches() {
        let t0 = Instant::now();
        let mut a = s(t0, 0, 1, 0.0);
        let mut b = s(t0, 30, 1, 0.0);
        a.ctxt_switches = Some(100);
        b.ctxt_switches = Some(130);
        let i = summarize(&[a, b]).unwrap();
        assert_eq!(i.wakeups_per_min, Some(60.0));
    }

    #[test]
    fn missing_data_stays_null() {
        let t0 = Instant::now();
        let mut a = s(t0, 0, 1, 0.0);
        a.wakeups_per_min = None;
        a.phys_footprint_bytes = None;
        let i = summarize(&[a]).unwrap();
        assert_eq!(i.wakeups_per_min, None);
        assert_eq!(i.phys_footprint_bytes, None);
        assert!(summarize(&[]).is_none());
    }
}
