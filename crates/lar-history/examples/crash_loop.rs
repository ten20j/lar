//! Crash test for `history.db`: `--path FILE [--iterations N]`.
//!
//! The parent respawns itself in child mode N times. Each child opens the file and appends batches
//! of 50 readings over 20 series with an increasing counter, packing every 10th batch, and prints
//! `ACK <n>` after each append returns. The parent SIGKILLs it after 50-500 ms, reopens the file,
//! runs `PRAGMA integrity_check` (must be `ok`) and checks that every acknowledged batch's readings
//! are present, whether still staged or already packed. The counter carries on across iterations.

#[cfg(not(feature = "sqlite"))]
fn main() {
    eprintln!("crash_loop needs the `sqlite` feature");
    std::process::exit(2);
}

#[cfg(feature = "sqlite")]
fn main() {
    imp::main();
}

#[cfg(feature = "sqlite")]
mod imp {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use jiff::Timestamp;
    use lar_history::sqlite::SqliteHistory;
    use lar_history::{
        HistoryStore, Op, Page, ReadingsQuery, Recorded, SeriesKey, SeriesKind, hour_of,
    };

    /// 2026-11-08T00:00:00Z in milliseconds.
    const BASE_MS: i64 = 1_794_000_000_000 - 1_794_000_000_000 % 86_400_000;
    const SERIES: usize = 20;
    const BATCH: usize = 50;

    fn usage() -> ! {
        eprintln!(
            "usage: crash_loop --path FILE [--iterations N]\n(child mode is internal: --child --start N)"
        );
        std::process::exit(2);
    }

    fn entity(s: usize) -> String {
        format!("sensor.crash_{s:02}")
    }

    /// Reading `k` of batch `n`: a global index, one per second, so no two share a time.
    fn index(n: u64, k: usize) -> u64 {
        n * BATCH as u64 + k as u64
    }

    fn at_ms(i: u64) -> i64 {
        BASE_MS + i64::try_from(i).unwrap_or(0) * 1000
    }

    fn batch(n: u64) -> Vec<Op> {
        (0..BATCH)
            .map(|k| Op::Reading {
                key: SeriesKey {
                    entity_id: entity(k % SERIES),
                    kind: SeriesKind::Numeric,
                    unit: "°C".into(),
                },
                at_ms: at_ms(index(n, k)),
                raw: Some(index(n, k).to_string()),
            })
            .collect()
    }

    fn child(path: &Path, start: u64) -> ! {
        let mut store = SqliteHistory::open(path).unwrap_or_else(|e| {
            eprintln!("child: cannot open: {e}");
            std::process::exit(1);
        });
        let mut out = std::io::stdout();
        let mut n = start;
        loop {
            n += 1;
            if let Err(e) = store.append(&batch(n)) {
                eprintln!("child: append failed: {e}");
                std::process::exit(1);
            }
            if n.is_multiple_of(10) {
                let last = at_ms(index(n, BATCH - 1));
                if let Err(e) = store.pack(hour_of(last)) {
                    eprintln!("child: pack failed: {e}");
                    std::process::exit(1);
                }
            }
            if writeln!(out, "ACK {n}").and_then(|()| out.flush()).is_err() {
                std::process::exit(1);
            }
        }
    }

    /// xorshift64, seeded from the clock: good enough for picking kill times.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    /// Reopens the file and checks integrity and that batches 1..=acked are all there.
    fn verify(path: &Path, acked: u64) -> Result<(), String> {
        {
            let conn = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
            let check: String = conn
                .query_row("PRAGMA integrity_check", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if check != "ok" {
                return Err(format!("integrity_check: {check}"));
            }
        }
        let mut store = SqliteHistory::open(path).map_err(|e| format!("reopen: {e}"))?;
        if acked == 0 {
            return Ok(());
        }
        let start = Timestamp::from_millisecond(BASE_MS).map_err(|e| e.to_string())?;
        let end = Timestamp::from_millisecond(at_ms(index(acked + 1, 0)) + 1)
            .map_err(|e| e.to_string())?;
        for s in 0..SERIES {
            let page = store
                .readings(&ReadingsQuery {
                    entity_id: entity(s),
                    start,
                    end,
                    page: Page::Newest,
                    limit: 10_000_000,
                })
                .map_err(|e| format!("readings: {e}"))?;
            let found: HashMap<i64, f64> = page
                .rows
                .iter()
                .filter_map(|r| match r.value {
                    Recorded::Num(v) => Some((r.at.as_millisecond(), v)),
                    _ => None,
                })
                .collect();
            for n in 1..=acked {
                for k in (0..BATCH).filter(|k| k % SERIES == s) {
                    let i = index(n, k);
                    match found.get(&at_ms(i)) {
                        Some(v) if (*v - i as f64).abs() < 1e-9 => {}
                        other => {
                            return Err(format!(
                                "batch {n} reading {k} ({}): found {other:?}",
                                entity(s)
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn main() {
        let mut path: Option<PathBuf> = None;
        let mut iterations = 100u32;
        let mut start = 0u64;
        let mut is_child = false;
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            if flag == "--child" {
                is_child = true;
                continue;
            }
            let value = args.next().unwrap_or_else(|| usage());
            match flag.as_str() {
                "--path" => path = Some(PathBuf::from(value)),
                "--iterations" => iterations = value.parse().unwrap_or_else(|_| usage()),
                "--start" => start = value.parse().unwrap_or_else(|_| usage()),
                _ => usage(),
            }
        }
        let path = path.unwrap_or_else(|| usage());
        if is_child {
            child(&path, start);
        }

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x9e37_79b9, |d| d.as_nanos() as u64)
            | 1;
        let mut rng = Rng(seed);
        let exe = std::env::current_exe().expect("current_exe");
        let mut failures = 0u32;
        let mut acked = 0u64;
        let mut kills_before_ack = 0u32;

        for i in 1..=iterations {
            let mut proc = Command::new(&exe)
                .args(["--child", "--start", &acked.to_string(), "--path"])
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()
                .expect("spawn child");
            let stdout = proc.stdout.take().expect("child stdout");
            let reader = std::thread::spawn(move || {
                let mut last: Option<u64> = None;
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if let Some(n) = line.strip_prefix("ACK ").and_then(|v| v.parse().ok()) {
                        last = Some(n);
                    }
                }
                last
            });
            let delay = 50 + rng.next() % 451;
            std::thread::sleep(Duration::from_millis(delay));
            let _ = proc.kill();
            let _ = proc.wait();
            let last = reader.join().expect("reader thread");
            match last {
                Some(n) => acked = acked.max(n),
                None => kills_before_ack += 1,
            }
            match verify(&path, acked) {
                Ok(()) => {
                    println!("iteration {i}: ok (killed at {delay} ms, acked through {acked})")
                }
                Err(e) => {
                    failures += 1;
                    println!("iteration {i}: FAIL {e}");
                }
            }
        }
        println!(
            "history: {iterations} iterations, {failures} failure(s), {acked} acknowledged batches, {kills_before_ack} kill(s) before the first ACK"
        );
        std::process::exit(i32::from(failures > 0));
    }
}
