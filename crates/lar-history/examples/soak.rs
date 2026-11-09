//! Soak run for `history.db`: `--series 200 --interval 30 --days 7 --path FILE [--change-every N]`.
//!
//! Drives `SqliteHistory` directly with simulated time, the way the recorder task would: one
//! batch every `--interval` seconds, a pack at each hour's start plus 60 s, a purge every
//! simulated day. Every series is a one-decimal random walk (fixed seed). A series changes on
//! every Nth step (`--change-every`, default 1 = every reading, the worst case); its first
//! reading is always written. Each series also gets a 5-minute statistics row per window.
//!
//! Prints bytes per reading, file size per simulated day, the largest WAL seen, and the WAL
//! growth per batch and per pack. WAL growth is the number of valid frames (pages) the call
//! appended, read from the WAL file itself (a file that is reused after a checkpoint never
//! shrinks, so its length alone would undercount); the largest WAL is the largest file length.

#[cfg(not(feature = "sqlite"))]
fn main() {
    eprintln!("soak needs the `sqlite` feature");
    std::process::exit(2);
}

#[cfg(feature = "sqlite")]
fn main() {
    imp::main();
}

#[cfg(feature = "sqlite")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use jiff::Timestamp;
    use lar_history::sqlite::SqliteHistory;
    use lar_history::{HistoryStore, Op, Rules, SeriesKey, SeriesKind, hour_of};

    /// 2026-11-08T00:00:00Z in milliseconds.
    const BASE_MS: i64 = 1_794_000_000_000 - 1_794_000_000_000 % 86_400_000;

    fn usage() -> ! {
        eprintln!(
            "usage: soak --path FILE [--series N] [--interval SECS] [--days N] [--change-every N]"
        );
        std::process::exit(2);
    }

    /// xorshift64 with a fixed seed, so two runs write the same data.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn size(path: &Path) -> u64 {
        std::fs::metadata(path).map_or(0, |m| m.len())
    }

    fn wal_of(path: &Path) -> PathBuf {
        let mut s = path.as_os_str().to_owned();
        s.push("-wal");
        PathBuf::from(s)
    }

    /// The WAL's salt, its count of valid frames (those carrying the header's salt) and the
    /// frame size in bytes; zeros without a WAL. A checkpoint that restarts the log changes
    /// the salt, so frames left over from before it are not counted.
    fn wal_state(path: &Path) -> (u64, u64, u64) {
        let Ok(bytes) = std::fs::read(path) else {
            return (0, 0, 0);
        };
        if bytes.len() < 32 {
            return (0, 0, 0);
        }
        let be = |b: &[u8]| u64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let page = be(&bytes[8..12]);
        let salt = (be(&bytes[16..20]) << 32) | be(&bytes[20..24]);
        let frame = page + 24;
        let mut frames = 0;
        let mut at = 32usize;
        while at + frame as usize <= bytes.len() {
            let f = &bytes[at..at + 24];
            if (be(&f[8..12]) << 32) | be(&f[12..16]) != salt {
                break;
            }
            frames += 1;
            at += frame as usize;
        }
        (salt, frames, frame)
    }

    /// Frames appended between two states: all of `after`'s when the log was restarted.
    fn frames_between(before: (u64, u64, u64), after: (u64, u64, u64)) -> u64 {
        if before.0 == after.0 {
            after.1.saturating_sub(before.1)
        } else {
            after.1
        }
    }

    /// Running totals of WAL growth for one kind of call.
    #[derive(Default)]
    struct Growth {
        calls: u64,
        total: u64,
        max: u64,
    }
    impl Growth {
        fn add(&mut self, grew: u64) {
            self.calls += 1;
            self.total += grew;
            self.max = self.max.max(grew);
        }
        fn mean(&self) -> f64 {
            self.total as f64 / self.calls.max(1) as f64
        }
    }

    pub fn main() {
        let mut path: Option<PathBuf> = None;
        let (mut series, mut interval, mut days, mut change_every) = (200usize, 30i64, 7i64, 1u64);
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args.next().unwrap_or_else(|| usage());
            match flag.as_str() {
                "--path" => path = Some(PathBuf::from(value)),
                "--series" => series = value.parse().unwrap_or_else(|_| usage()),
                "--interval" => interval = value.parse().unwrap_or_else(|_| usage()),
                "--days" => days = value.parse().unwrap_or_else(|_| usage()),
                "--change-every" => change_every = value.parse().unwrap_or_else(|_| usage()),
                _ => usage(),
            }
        }
        let path = path.unwrap_or_else(|| usage());
        if series == 0 || interval <= 0 || days <= 0 || change_every == 0 {
            usage();
        }
        let wal = wal_of(&path);
        let mut store = SqliteHistory::open(&path).unwrap_or_else(|e| {
            eprintln!("cannot open {}: {e}", path.display());
            std::process::exit(1);
        });
        let keys: Vec<SeriesKey> = (0..series)
            .map(|s| SeriesKey {
                entity_id: format!("sensor.soak_{s:03}"),
                kind: SeriesKind::Numeric,
                unit: "°C".into(),
            })
            .collect();
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        // Tenths of a degree; each series starts somewhere in 15.0-25.0.
        let mut value: Vec<i64> = (0..series)
            .map(|_| 150 + (rng.next() % 100) as i64)
            .collect();
        // Statistics window per series: sum of values, count, min, max.
        let mut win: Vec<(i64, i64, i64, i64)> = value.iter().map(|&v| (0, 0, v, v)).collect();

        let rules = Rules::default();
        let end_ms = BASE_MS + days * 86_400_000;
        let step_ms = interval * 1000;
        let (mut batch_growth, mut pack_growth) = (Growth::default(), Growth::default());
        let (mut readings, mut stat_rows) = (0u64, 0u64);
        let (mut max_wal, mut batch_nanos, mut frame_bytes) = (0u64, 0u128, 4120u64);
        let mut packed_hour = hour_of(BASE_MS) - 1;
        let mut day_sizes: Vec<(u64, u64)> = Vec::new();
        let mut step: u64 = 0;
        let started = Instant::now();

        let mut t = BASE_MS;
        while t < end_ms {
            let mut ops = Vec::new();
            for s in 0..series {
                let changes = step == 0 || (step + s as u64).is_multiple_of(change_every);
                if changes {
                    if step > 0 {
                        // -2..=+2 tenths, mostly small moves.
                        value[s] += (rng.next() % 5) as i64 - 2;
                    }
                    ops.push(Op::Reading {
                        key: keys[s].clone(),
                        at_ms: t,
                        raw: Some(format!(
                            "{}.{}",
                            value[s].div_euclid(10),
                            value[s].rem_euclid(10)
                        )),
                    });
                    readings += 1;
                }
                // Statistics see every poll, whether or not it changed (D34).
                let w = &mut win[s];
                w.0 += value[s];
                w.1 += 1;
                w.2 = w.2.min(value[s]);
                w.3 = w.3.max(value[s]);
            }
            // The 5-minute window that ends at the next step closes now.
            let next = t + step_ms;
            if next.div_euclid(300_000) != t.div_euclid(300_000) {
                let start_s = t.div_euclid(300_000) * 300;
                for s in 0..series {
                    let (sum, n, lo, hi) = win[s];
                    ops.push(Op::Stat5m {
                        key: keys[s].clone(),
                        start_s,
                        mean: sum as f64 / n as f64 / 10.0,
                        min: lo as f64 / 10.0,
                        max: hi as f64 / 10.0,
                        secs: n as f64 * interval as f64,
                    });
                    stat_rows += 1;
                    win[s] = (0, 0, value[s], value[s]);
                }
            }
            let before = wal_state(&wal);
            let clock = Instant::now();
            store.append(&ops).unwrap_or_else(|e| fail("append", &e));
            batch_nanos += clock.elapsed().as_nanos();
            let after = wal_state(&wal);
            batch_growth.add(frames_between(before, after));
            frame_bytes = frame_bytes.max(after.2);
            max_wal = max_wal.max(size(&wal));

            // Pack at HH:01 for the hour that just ended.
            let hour = hour_of(t);
            if t - hour * 3_600_000 >= 60_000 && packed_hour < hour - 1 {
                let before = wal_state(&wal);
                store.pack(hour).unwrap_or_else(|e| fail("pack", &e));
                let after = wal_state(&wal);
                pack_growth.add(frames_between(before, after));
                max_wal = max_wal.max(size(&wal));
                packed_hour = hour - 1;
            }
            // Purge at each simulated midnight (after the step that crosses it).
            if next.div_euclid(86_400_000) != t.div_euclid(86_400_000) {
                let now = Timestamp::from_millisecond(next).unwrap_or(Timestamp::UNIX_EPOCH);
                store
                    .purge(now, &rules)
                    .unwrap_or_else(|e| fail("purge", &e));
                max_wal = max_wal.max(size(&wal));
                day_sizes.push((size(&path), size(&wal)));
            }
            t = next;
            step += 1;
        }
        // Closing the last connection checkpoints and removes the WAL.
        drop(store);
        let final_bytes = size(&path);

        println!(
            "series {series}  interval {interval}s  days {days}  change every {change_every} reading(s)"
        );
        println!("readings written       {readings}");
        println!("5-minute stat rows     {stat_rows}");
        println!(
            "final file             {final_bytes} B ({:.2} MB)",
            final_bytes as f64 / 1e6
        );
        println!(
            "bytes per reading      {:.2}",
            final_bytes as f64 / readings as f64
        );
        let mut prev = 0u64;
        for (i, (db, w)) in day_sizes.iter().enumerate() {
            println!(
                "day {:>2} end: file {db} B, wal {w} B, +{} B",
                i + 1,
                db.saturating_sub(prev)
            );
            prev = *db;
        }
        if day_sizes.len() >= 2 {
            let first = day_sizes[0].0;
            let last = day_sizes[day_sizes.len() - 1].0;
            println!(
                "size per day (day 1 to day {})  {} B",
                day_sizes.len(),
                (last - first) / (day_sizes.len() as u64 - 1)
            );
        }
        println!("max WAL seen           {max_wal} B");
        println!(
            "WAL growth per batch   mean {:.2} pages ({:.0} B), max {} pages ({} batches)",
            batch_growth.mean(),
            batch_growth.mean() * frame_bytes as f64,
            batch_growth.max,
            batch_growth.calls
        );
        println!(
            "WAL growth per pack    mean {:.1} pages ({:.0} B), max {} pages ({} packs)",
            pack_growth.mean(),
            pack_growth.mean() * frame_bytes as f64,
            pack_growth.max,
            pack_growth.calls
        );
        println!(
            "append time per batch  {:.2} ms; whole run {:.1} s",
            batch_nanos as f64 / batch_growth.calls.max(1) as f64 / 1e6,
            started.elapsed().as_secs_f64()
        );
    }

    fn fail(what: &str, e: &lar_history::HistoryError) -> ! {
        eprintln!("{what} failed: {e}");
        std::process::exit(1);
    }
}
