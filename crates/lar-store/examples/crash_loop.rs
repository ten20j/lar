//! Crash test: `--backend sqlite|redb --path FILE --iterations N`.
//!
//! The parent respawns itself in child mode N times. Each child opens the same store and writes
//! `put_state` in a loop with an increasing counter, printing `ACK <n>` after each call returns.
//! The parent SIGKILLs it after 50-500 ms, reopens the store and checks the last acknowledged
//! counter is present (equal or newer). The counter carries on across iterations.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lar_plugin_api::State;
#[cfg(any(feature = "sqlite", feature = "redb"))]
use lar_store::Backend;
use lar_store::Store;

const ENTITY: &str = "sensor.crash";

fn usage() -> ! {
    eprintln!(
        "usage: crash_loop --backend sqlite|redb --path FILE [--iterations N]\n(child mode is internal: --child)"
    );
    std::process::exit(2);
}

fn backend_of(name: &str) -> Backend {
    match name {
        #[cfg(feature = "sqlite")]
        "sqlite" => Backend::Sqlite,
        #[cfg(feature = "redb")]
        "redb" => Backend::Redb,
        other => {
            eprintln!("error: backend `{other}` is unknown or not compiled in");
            std::process::exit(2);
        }
    }
}

fn state(n: u64) -> State {
    serde_json::from_value(serde_json::json!({
        "entity_id": ENTITY,
        "state": n.to_string(),
        "attributes": {},
        "last_changed": "2026-11-07T20:00:00Z",
        "last_updated": "2026-11-07T20:00:00Z",
    }))
    .expect("valid state")
}

/// The counter currently in the store, if any.
fn stored_counter(store: &mut dyn Store) -> Result<Option<u64>, String> {
    let states = store.load_states().map_err(|e| e.to_string())?;
    Ok(states
        .iter()
        .find(|s| s.entity_id.to_string() == ENTITY)
        .and_then(|s| s.state.to_string().parse().ok()))
}

fn child(backend: &str, path: &Path) -> ! {
    let mut store = lar_store::open(backend_of(backend), path).unwrap_or_else(|e| {
        eprintln!("child: cannot open store: {e}");
        std::process::exit(1);
    });
    let start = stored_counter(store.as_mut()).unwrap_or(None).unwrap_or(0);
    let mut out = std::io::stdout();
    let mut n = start;
    loop {
        n += 1;
        if let Err(e) = store.put_state(&state(n)) {
            eprintln!("child: put_state failed: {e}");
            std::process::exit(1);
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

fn main() {
    let mut backend = String::from("sqlite");
    let mut path: Option<PathBuf> = None;
    let mut iterations = 100u32;
    let mut is_child = false;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        if flag == "--child" {
            is_child = true;
            continue;
        }
        let value = args.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--backend" => backend = value,
            "--path" => path = Some(PathBuf::from(value)),
            "--iterations" => iterations = value.parse().unwrap_or_else(|_| usage()),
            _ => usage(),
        }
    }
    let path = path.unwrap_or_else(|| usage());
    if is_child {
        child(&backend, &path);
    }

    let seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x9e37_79b9, |d| d.as_nanos() as u64)
        | 1;
    let mut rng = Rng(seed);
    let exe = std::env::current_exe().expect("current_exe");
    let mut failures = 0u32;
    let mut total_acks = 0u64;
    let mut kills_before_ack = 0u32;

    for i in 1..=iterations {
        let mut proc = Command::new(&exe)
            .args(["--child", "--backend", &backend, "--path"])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn child");
        let stdout = proc.stdout.take().expect("child stdout");
        let reader = std::thread::spawn(move || {
            let mut last: Option<u64> = None;
            let mut count = 0u64;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(n) = line.strip_prefix("ACK ").and_then(|v| v.parse().ok()) {
                    last = Some(n);
                    count += 1;
                }
            }
            (last, count)
        });
        let delay = 50 + rng.next() % 451;
        std::thread::sleep(Duration::from_millis(delay));
        let _ = proc.kill();
        let _ = proc.wait();
        let (last_ack, count) = reader.join().expect("reader thread");
        total_acks += count;

        match lar_store::open(backend_of(&backend), &path) {
            Err(e) => {
                failures += 1;
                println!("iteration {i}: FAIL store did not open after kill: {e}");
            }
            Ok(mut store) => match (stored_counter(store.as_mut()), last_ack) {
                (Err(e), _) => {
                    failures += 1;
                    println!("iteration {i}: FAIL cannot read states: {e}");
                }
                (Ok(found), Some(acked)) => {
                    if found.is_some_and(|f| f >= acked) {
                        println!(
                            "iteration {i}: ok (killed at {delay} ms, acked {acked}, found {})",
                            found.unwrap_or(0)
                        );
                    } else {
                        failures += 1;
                        println!(
                            "iteration {i}: FAIL acknowledged write {acked} missing (found {found:?})"
                        );
                    }
                }
                (Ok(_), None) => {
                    kills_before_ack += 1;
                    println!("iteration {i}: ok (killed at {delay} ms before any ACK)");
                }
            },
        }
    }
    println!(
        "{backend}: {iterations} iterations, {failures} failure(s), {total_acks} acknowledged writes, {kills_before_ack} kill(s) before the first ACK"
    );
    std::process::exit(i32::from(failures > 0));
}
