//! Phase 0's template behavior through the Phase 1 signatures (F0b). Card T replaces this file.

use std::sync::Arc;

use jiff::Timestamp;
use lar_automation::{Templates, Vars};
use lar_core::{Bus, FakeClock, StateMachine};
use serde_json::json;

fn templates() -> Templates {
    let clock = FakeClock::new("2026-11-07T20:00:00Z".parse::<Timestamp>().unwrap());
    let states = Arc::new(StateMachine::new(Bus::new(), clock.clone()));
    Templates::new(
        clock,
        jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
        states,
    )
}

#[test]
fn now_renders_rfc3339_in_the_home_zone() {
    let t = templates();
    assert_eq!(
        t.render_str("{{ now() }}", &Vars::new()).unwrap(),
        "2026-11-07T12:00:00-08:00"
    );
}

#[test]
fn variables_are_the_context_and_undefined_is_an_error() {
    let t = templates();
    let mut vars = Vars::new();
    vars.set("trigger", json!({"platform": "manual"}));
    assert_eq!(
        t.render_str("{{ trigger.platform }}", &vars).unwrap(),
        "manual"
    );
    assert!(t.render_str("{{ nope }}", &vars).is_err());
}

#[test]
fn render_value_walks_objects_and_keeps_other_types() {
    let t = templates();
    let mut vars = Vars::new();
    vars.set("p", json!("x"));
    let out = t
        .render_value(&json!({"a": "{{ p }}", "n": [7, true, "{{ p }}!"]}), &vars)
        .unwrap();
    assert_eq!(out, json!({"a": "x", "n": [7, true, "x!"]}));
}

#[test]
fn is_template_and_check() {
    let t = templates();
    assert!(Templates::is_template("{{ 1 }}"));
    assert!(Templates::is_template("{% if x %}y{% endif %}"));
    assert!(!Templates::is_template("plain"));
    assert!(t.check("{{ ok }}").is_ok());
    assert!(t.check("{{ unclosed").is_err());
}

#[test]
fn eval_bool_follows_result_as_boolean() {
    let t = templates();
    let v = Vars::new();
    for yes in ["true", "True", "yes", "on", "enable", "1", "2.5"] {
        assert!(t.eval_bool(yes, &v).unwrap(), "{yes}");
    }
    for no in ["false", "no", "off", "0", "", "banana"] {
        assert!(!t.eval_bool(no, &v).unwrap(), "{no}");
    }
}
