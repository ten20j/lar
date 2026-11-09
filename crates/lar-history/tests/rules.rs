//! Tests for the recording rules and glob matching.

use std::time::Duration;

use lar_config::{EntityRule, HistoryConfig, KeepRaw};
use lar_history::rules::{Rules, glob_match};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A config from the top-level keep_raw, exclude globs and `(key, rule)` pairs.
fn config(keep_raw: KeepRaw, exclude: &[&str], rules: Vec<(&str, EntityRule)>) -> HistoryConfig {
    HistoryConfig {
        keep_raw,
        exclude: exclude.iter().map(|s| s.to_string()).collect(),
        entities: rules.into_iter().map(|(k, r)| (k.to_string(), r)).collect(),
        ..HistoryConfig::default()
    }
}

fn rule(
    exclude: Option<bool>,
    keep_raw: Option<KeepRaw>,
    interval: Option<u64>,
    change: Option<f64>,
) -> EntityRule {
    EntityRule {
        exclude,
        keep_raw,
        min_interval: interval.map(secs),
        min_change: change,
    }
}

fn interval_rule(s: u64) -> EntityRule {
    rule(None, None, Some(s), None)
}

fn year() -> KeepRaw {
    KeepRaw::For(secs(365 * 86400))
}

#[test]
fn glob_cases() {
    assert!(glob_match("sensor.*", "sensor.a"));
    assert!(glob_match("sensor.*", "sensor."));
    assert!(!glob_match("sensor.*", "switch.a"));
    assert!(glob_match("*", "anything.at_all"));
    assert!(glob_match("*", ""));
    assert!(glob_match("sensor.?", "sensor.a"));
    assert!(!glob_match("sensor.?", "sensor.ab"));
    assert!(!glob_match("sensor.?", "sensor."));
    assert!(glob_match("*_temperature", "sensor.evelyn_temperature"));
    assert!(glob_match("a*b*c", "abc"));
    assert!(glob_match("a*b*c", "axxbyyc"));
    assert!(!glob_match("a*b*c", "axxbyy"));
    assert!(glob_match("a*b", "abab"));
}

#[test]
fn exact_key_beats_wildcard() {
    let c = config(
        year(),
        &[],
        vec![
            ("sensor.*_temperature", interval_rule(60)),
            ("sensor.evelyn_temperature", interval_rule(5)),
        ],
    );
    let r = Rules::from_config(&c).unwrap();
    assert_eq!(
        r.for_entity("sensor.evelyn_temperature").min_interval,
        secs(5)
    );
    assert_eq!(r.for_entity("sensor.x_temperature").min_interval, secs(60));
}

#[test]
fn most_literal_characters_wins() {
    let c = config(
        year(),
        &[],
        vec![
            ("sensor.*", interval_rule(60)),
            ("sensor.evelyn_*", interval_rule(5)),
        ],
    );
    let r = Rules::from_config(&c).unwrap();
    assert_eq!(r.for_entity("sensor.evelyn_power").min_interval, secs(5));
    assert_eq!(r.for_entity("sensor.other").min_interval, secs(60));
}

#[test]
fn ties_go_to_the_alphabetically_first_pattern() {
    let c = config(
        year(),
        &[],
        vec![
            ("sensor.a*", interval_rule(1)),
            ("sensor.*a", interval_rule(2)),
        ],
    );
    let r = Rules::from_config(&c).unwrap();
    // Both have 7 literal characters; "sensor.*a" sorts before "sensor.a*".
    assert_eq!(r.for_entity("sensor.aa").min_interval, secs(2));
}

#[test]
fn exclude_glob_wins_over_any_rule() {
    let c = config(
        year(),
        &["sensor.*_signal"],
        vec![
            ("sensor.x_signal", rule(Some(false), None, Some(5), None)),
            ("sensor.y", rule(Some(true), None, None, None)),
        ],
    );
    let r = Rules::from_config(&c).unwrap();
    assert!(r.for_entity("sensor.x_signal").exclude);
    assert!(r.for_entity("sensor.y").exclude);
    assert!(!r.for_entity("sensor.z").exclude);
}

#[test]
fn unset_fields_fall_back_to_the_top_level() {
    let thirty = KeepRaw::For(secs(30 * 86400));
    let c = config(
        thirty,
        &[],
        vec![
            ("sensor.a", rule(None, None, None, Some(0.5))),
            ("sensor.b", rule(None, Some(KeepRaw::Forever), None, None)),
        ],
    );
    let r = Rules::from_config(&c).unwrap();
    let a = r.for_entity("sensor.a");
    assert_eq!(a.keep_raw, thirty);
    assert_eq!(a.min_interval, Duration::ZERO);
    assert_eq!(a.min_change, 0.5);
    assert_eq!(r.for_entity("sensor.b").keep_raw, KeepRaw::Forever);
    assert_eq!(r.for_entity("sensor.b").min_change, 0.0);
    assert_eq!(r.for_entity("sensor.none").keep_raw, thirty);
}

#[test]
fn default_rules_exclude_nothing_and_keep_a_year() {
    let e = Rules::default().for_entity("sensor.a");
    assert!(!e.exclude);
    assert_eq!(e.keep_raw, year());
    assert_eq!(e.min_interval, Duration::ZERO);
    assert_eq!(e.min_change, 0.0);
}

#[test]
fn bad_globs_are_listed() {
    let c = config(
        year(),
        &["Sensor.X"],
        vec![("sensor.[ab]", rule(None, None, None, None))],
    );
    let e = Rules::from_config(&c).unwrap_err();
    assert_eq!(e.len(), 2, "{e:?}");
}
