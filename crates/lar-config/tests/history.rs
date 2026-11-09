//! Tests for the `history:` section of lar.yaml.

use std::time::Duration;

use lar_config::history::validate;
use lar_config::{EntityRule, HistoryConfig, KeepRaw, load};

fn load_history(yaml: &str) -> Result<HistoryConfig, String> {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("lar.yaml"), yaml).unwrap();
    load(d.path())
        .map(|c| c.lar.history)
        .map_err(|e| e.to_string())
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn example_loads_as_written() {
    let c = load_history(
        "history:\n  keep_raw: 365d\n  exclude: [\"sensor.*_signal_strength\"]\n  entities:\n    \"sensor.*_temperature\": { keep_raw: forever }\n    \"sensor.circuit_*\": { keep_raw: 30d, min_interval: 10s }\n",
    )
    .unwrap();
    assert_eq!(c.keep_raw, KeepRaw::For(secs(365 * 86400)));
    assert_eq!(c.exclude, ["sensor.*_signal_strength"]);
    assert_eq!(
        c.entities["sensor.*_temperature"].keep_raw,
        Some(KeepRaw::Forever)
    );
    let r = &c.entities["sensor.circuit_*"];
    assert_eq!(r.keep_raw, Some(KeepRaw::For(secs(30 * 86400))));
    assert_eq!(r.min_interval, Some(secs(10)));
    assert!(validate(&c).is_empty());
}

#[test]
fn spans_parse() {
    for (text, want) in [
        ("12h", 43200),
        ("365d", 365 * 86400),
        ("4w", 4 * 7 * 86400),
        ("7200", 7200),
    ] {
        let c = load_history(&format!("history:\n  keep_raw: {text}\n")).unwrap();
        assert_eq!(c.keep_raw, KeepRaw::For(secs(want)), "{text}");
    }
    // Short spans are checked through min_interval, which allows them.
    for (text, want) in [("30s", 30), ("10m", 600), ("45", 45)] {
        let y = format!("history:\n  entities:\n    sensor.a: {{ min_interval: {text} }}\n");
        let c = load_history(&y).unwrap();
        assert_eq!(c.entities["sensor.a"].min_interval, Some(secs(want)));
    }
}

#[test]
fn bad_spans_fail_with_the_message_and_position() {
    for bad in ["1.5h", "\"10 m\"", "-5s", "5y", "\"\""] {
        let e = load_history(&format!("history:\n  keep_raw: {bad}\n")).unwrap_err();
        assert!(
            e.contains(
                "expected a number with a unit, such as 30s, 10m, 12h, 365d or 4w or forever"
            ),
            "{bad}: {e}"
        );
        assert!(e.contains("lar.yaml:2:"), "{bad}: {e}");
    }
    let e = load_history("history:\n  keep_raw: 5y\n").unwrap_err();
    assert!(e.contains("`5y`"), "{e}");
}

#[test]
fn ranges_are_enforced() {
    assert!(load_history("history:\n  keep_raw: 30m\n").is_err());
    assert!(load_history("history:\n  keep_raw: 1h\n").is_ok());
    assert!(load_history("history:\n  entities:\n    sensor.a: { min_interval: 2d }\n").is_err());
    assert!(load_history("history:\n  entities:\n    sensor.a: { min_interval: 1d }\n").is_ok());
    let e = load_history("history:\n  flush_interval: 0s\n").unwrap_err();
    assert!(e.contains("lar.yaml:2:"), "{e}");
    assert!(load_history("history:\n  flush_interval: 11m\n").is_err());
    assert!(load_history("history:\n  flush_interval: 10m\n").is_ok());
    assert!(load_history("history:\n  entities:\n    sensor.a: { min_change: -1 }\n").is_err());
    let c = load_history("history:\n  entities:\n    sensor.a: { min_change: 0 }\n").unwrap();
    assert_eq!(c.entities["sensor.a"].min_change, Some(0.0));
}

#[test]
fn sensors_key_is_an_unknown_field() {
    let e = load_history("history:\n  sensors: {}\n").unwrap_err();
    assert!(e.contains("sensors"), "{e}");
}

#[test]
fn validate_reports_bad_globs() {
    let rule: EntityRule = serde_saphyr::from_str("exclude: true").unwrap();
    let c = HistoryConfig {
        exclude: vec!["Sensor.X".into(), "sensor.ok_*".into()],
        entities: ["sensor.a b", "sensor.[ab]"]
            .into_iter()
            .map(|k| (k.to_string(), rule.clone()))
            .collect(),
        ..HistoryConfig::default()
    };
    let v = validate(&c);
    assert_eq!(v.len(), 3, "{v:?}");
    for g in ["Sensor.X", "sensor.a b", "sensor.[ab]"] {
        assert!(
            v.iter().any(|m| m.contains(&format!("`{g}`"))),
            "{g}: {v:?}"
        );
    }
}
