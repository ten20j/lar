//! Measures `put_state` latency: `--backend sqlite|redb --count N --path FILE`.

use std::path::PathBuf;
use std::time::Instant;

use lar_plugin_api::State;
#[cfg(any(feature = "sqlite", feature = "redb"))]
use lar_store::Backend;
use lar_store::Store;

fn usage() -> ! {
    eprintln!("usage: write_latency --backend sqlite|redb --count N --path FILE");
    std::process::exit(2);
}

fn main() {
    let mut backend = String::from("sqlite");
    let mut count = 1000usize;
    let mut path: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--backend" => backend = value,
            "--count" => count = value.parse().unwrap_or_else(|_| usage()),
            "--path" => path = Some(PathBuf::from(value)),
            _ => usage(),
        }
    }
    let path = path.unwrap_or_else(|| usage());
    if count == 0 {
        usage();
    }

    let backend = match backend.as_str() {
        #[cfg(feature = "sqlite")]
        "sqlite" => Backend::Sqlite,
        #[cfg(feature = "redb")]
        "redb" => Backend::Redb,
        other => {
            eprintln!(
                "error: backend `{other}` is unknown or not compiled in (enable its cargo feature)"
            );
            std::process::exit(2);
        }
    };
    let mut store: Box<dyn Store> = lar_store::open(backend, &path).unwrap_or_else(|e| {
        eprintln!("error: cannot open {}: {e}", path.display());
        std::process::exit(1);
    });

    let mut micros = Vec::with_capacity(count);
    for i in 0..count {
        // Built through JSON so the example needs no direct jiff dependency.
        let s: State = serde_json::from_value(serde_json::json!({
            "entity_id": format!("sensor.s{}", i % 50),
            "state": i.to_string(),
            "attributes": {},
            "last_changed": "2026-11-07T20:00:00Z",
            "last_updated": "2026-11-07T20:00:00Z",
        }))
        .expect("valid state");
        let t = Instant::now();
        if let Err(e) = store.put_state(&s) {
            eprintln!("error: put_state failed: {e}");
            std::process::exit(1);
        }
        micros.push(t.elapsed().as_micros());
    }
    micros.sort_unstable();
    let pct = |p: usize| micros[(micros.len() * p / 100).min(micros.len() - 1)];
    println!(
        "{count} put_state calls: p50 {} us, p99 {} us, max {} us",
        pct(50),
        pct(99),
        micros[micros.len() - 1]
    );
}
