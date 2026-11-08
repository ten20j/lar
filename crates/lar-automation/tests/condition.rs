//! Card K: conditions with HA's rules.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::condition::{EvalCtx, evaluate, evaluate_all, validate};
use lar_automation::{Templates, Vars};
use lar_config::{Condition, DurationSpec};
use lar_core::{FakeClock, StateReader};
use lar_plugin_api::{EntityId, State};
use serde_json::{Value, json};

struct Fake(BTreeMap<String, Arc<State>>);

impl StateReader for Fake {
    fn get(&self, id: &str) -> Option<Arc<State>> {
        self.0.get(id).cloned()
    }
    fn all(&self) -> Vec<Arc<State>> {
        self.0.values().cloned().collect()
    }
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn tz() -> TimeZone {
    TimeZone::get("America/Los_Angeles").unwrap()
}

fn state(id: &str, st: &str, attrs: Value, changed: &str) -> Arc<State> {
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: st.to_owned(),
        attributes: attrs.as_object().cloned().unwrap_or_default(),
        last_changed: ts(changed),
        last_updated: ts(changed),
    })
}

/// 2026-11-07 20:00 UTC = 12:00 PST (a Saturday).
const NOON: &str = "2026-11-07T20:00:00Z";

struct Env {
    states: Arc<Fake>,
    templates: Templates,
    vars: Vars,
    tz: TimeZone,
}

fn env() -> Env {
    let mut m = BTreeMap::new();
    for s in [
        state(
            "light.a",
            "on",
            json!({"brightness": 200, "mode": "warm"}),
            "2026-11-07T19:00:00Z",
        ),
        state("light.b", "on", json!({}), "2026-11-07T19:59:00Z"),
        state("light.c", "off", json!({}), "2026-11-07T10:00:00Z"),
        state(
            "sensor.t",
            "21.5",
            json!({"unit": "C"}),
            "2026-11-07T19:00:00Z",
        ),
        state(
            "sensor.bad",
            "unavailable",
            json!({}),
            "2026-11-07T19:00:00Z",
        ),
    ] {
        m.insert(s.entity_id.to_string(), s);
    }
    let states = Arc::new(Fake(m));
    let clock = FakeClock::new(ts(NOON));
    let templates = Templates::new(clock, tz(), states.clone());
    let mut vars = Vars::new();
    vars.set("x", json!(5));
    Env {
        states,
        templates,
        vars,
        tz: tz(),
    }
}

fn eval_at(e: &Env, c: &Condition, now: &str) -> Result<bool, String> {
    let ctx = EvalCtx {
        states: &*e.states,
        templates: &e.templates,
        vars: &e.vars,
        now: ts(now),
        tz: &e.tz,
    };
    evaluate(c, &ctx)
}

fn eval(c: &Condition) -> bool {
    eval_at(&env(), c, NOON).unwrap()
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn st(ids: &[&str], want: &[&str]) -> Condition {
    Condition::State {
        entity_id: strs(ids),
        state: strs(want),
        attribute: None,
        for_: None,
        enabled: true,
    }
}

fn num(ids: &[&str], above: Option<f64>, below: Option<f64>) -> Condition {
    Condition::NumericState {
        entity_id: strs(ids),
        attribute: None,
        value_template: None,
        above,
        below,
        enabled: true,
    }
}

fn tmpl(s: &str) -> Condition {
    Condition::Template {
        value_template: s.to_owned(),
        enabled: true,
    }
}

fn time(after: Option<&str>, before: Option<&str>, weekday: &[&str]) -> Condition {
    Condition::Time {
        after: after.map(str::to_owned),
        before: before.map(str::to_owned),
        weekday: strs(weekday),
        enabled: true,
    }
}

#[test]
fn state_requires_every_entity_in_one_of_the_states() {
    assert!(eval(&st(&["light.a", "light.b"], &["on"])));
    assert!(!eval(&st(&["light.a", "light.c"], &["on"])));
    assert!(eval(&st(&["light.a", "light.c"], &["on", "off"])));
}

#[test]
fn state_missing_entity_is_false() {
    assert!(!eval(&st(&["light.nope"], &["on"])));
    assert!(!eval(&st(&["light.a", "light.nope"], &["on"])));
}

#[test]
fn state_attribute_compared_as_string() {
    let mut c = st(&["light.a"], &["200"]);
    if let Condition::State { attribute, .. } = &mut c {
        *attribute = Some("brightness".into());
    }
    assert!(eval(&c));
    if let Condition::State {
        attribute, state, ..
    } = &mut c
    {
        *attribute = Some("mode".into());
        *state = strs(&["warm"]);
    }
    assert!(eval(&c));
    if let Condition::State { attribute, .. } = &mut c {
        *attribute = Some("missing".into());
    }
    assert!(!eval(&c));
}

#[test]
fn state_for_met_and_not_met() {
    let mut c = st(&["light.a"], &["on"]);
    // light.a changed an hour ago.
    if let Condition::State { for_, .. } = &mut c {
        *for_ = Some(DurationSpec::Fixed(Duration::from_secs(30 * 60)));
    }
    assert!(eval(&c));
    if let Condition::State { for_, .. } = &mut c {
        *for_ = Some(DurationSpec::Fixed(Duration::from_secs(2 * 3600)));
    }
    assert!(!eval(&c));
    // light.b changed 60 s ago: exactly 60 s is enough, 61 s is not.
    let mut b = st(&["light.b"], &["on"]);
    if let Condition::State { for_, .. } = &mut b {
        *for_ = Some(DurationSpec::Fixed(Duration::from_secs(60)));
    }
    assert!(eval(&b));
    if let Condition::State { for_, .. } = &mut b {
        *for_ = Some(DurationSpec::Fixed(Duration::from_secs(61)));
    }
    assert!(!eval(&b));
}

#[test]
fn state_for_template_renders() {
    let mut c = st(&["light.a"], &["on"]);
    if let Condition::State { for_, .. } = &mut c {
        *for_ = Some(DurationSpec::Template("00:{{ 30 }}:00".into()));
    }
    assert!(eval(&c));
    if let Condition::State { for_, .. } = &mut c {
        *for_ = Some(DurationSpec::Template("{{ 7200 }}".into()));
    }
    assert!(!eval(&c));
}

#[test]
fn numeric_state_bounds_are_strict() {
    assert!(eval(&num(&["sensor.t"], Some(21.0), Some(22.0))));
    assert!(!eval(&num(&["sensor.t"], Some(21.5), None)));
    assert!(!eval(&num(&["sensor.t"], None, Some(21.5))));
    assert!(eval(&num(&["sensor.t"], Some(21.4), None)));
    assert!(eval(&num(&["sensor.t"], None, Some(21.6))));
}

#[test]
fn numeric_state_every_entity_and_missing_and_unparseable() {
    assert!(!eval(&num(&["sensor.t", "sensor.bad"], Some(0.0), None)));
    assert!(!eval(&num(&["sensor.bad"], Some(0.0), None)));
    assert!(!eval(&num(&["sensor.nope"], Some(0.0), None)));
}

#[test]
fn numeric_state_without_bounds_is_false_and_invalid() {
    let c = num(&["sensor.t"], None, None);
    assert!(!eval(&c));
    let e = env();
    assert!(!validate(&c, &e.templates).is_empty());
}

#[test]
fn numeric_state_attribute_and_value_template() {
    let mut c = num(&["light.a"], Some(100.0), Some(300.0));
    if let Condition::NumericState { attribute, .. } = &mut c {
        *attribute = Some("brightness".into());
    }
    assert!(eval(&c));
    let mut c = num(&["light.a"], Some(250.0), None);
    if let Condition::NumericState { value_template, .. } = &mut c {
        *value_template = Some("{{ state.attributes.brightness + 100 }}".into());
    }
    assert!(eval(&c));
    if let Condition::NumericState { value_template, .. } = &mut c {
        *value_template = Some("{{ state.attributes.brightness - 100 }}".into());
    }
    assert!(!eval(&c));
}

#[test]
fn template_uses_eval_bool_and_vars() {
    assert!(eval(&tmpl("{{ x > 1 }}")));
    assert!(!eval(&tmpl("{{ x > 10 }}")));
    assert!(eval(&tmpl("{{ 1 }}")));
    let e = env();
    assert!(eval_at(&e, &tmpl("{{ nope }}"), NOON).is_err());
}

#[test]
fn time_window_inside_one_day() {
    let c = time(Some("08:00"), Some("17:00"), &[]);
    assert!(eval(&c)); // 12:00
    assert!(!eval_at(&env(), &c, "2026-11-08T05:00:00Z").unwrap()); // 21:00 local
}

#[test]
fn time_window_wraps_midnight() {
    let c = time(Some("22:00"), Some("06:00"), &[]);
    let e = env();
    // Local times: 23:00, 05:59, 06:00 and 12:00 in PST (UTC-8).
    assert!(eval_at(&e, &c, "2026-11-08T07:00:00Z").unwrap());
    assert!(eval_at(&e, &c, "2026-11-07T13:59:00Z").unwrap());
    assert!(!eval_at(&e, &c, "2026-11-07T14:00:00Z").unwrap());
    assert!(!eval_at(&e, &c, NOON).unwrap());
    // 22:00 sharp is in; 21:59 is out.
    assert!(eval_at(&e, &c, "2026-11-08T06:00:00Z").unwrap());
    assert!(!eval_at(&e, &c, "2026-11-08T05:59:00Z").unwrap());
}

#[test]
fn time_open_bounds() {
    let e = env();
    assert!(eval_at(&e, &time(Some("11:00"), None, &[]), NOON).unwrap());
    assert!(!eval_at(&e, &time(Some("12:01"), None, &[]), NOON).unwrap());
    assert!(eval_at(&e, &time(None, Some("12:01"), &[]), NOON).unwrap());
    assert!(!eval_at(&e, &time(None, Some("12:00"), &[]), NOON).unwrap());
    assert!(eval_at(&e, &time(None, None, &[]), NOON).unwrap());
}

#[test]
fn time_uses_the_zone_not_utc() {
    // 20:00 UTC is 12:00 in Los Angeles; a UTC reading would fall outside this window.
    assert!(eval(&time(Some("11:00"), Some("13:00"), &[])));
}

#[test]
fn time_weekday_limits_days() {
    // NOON is a Saturday in LA.
    assert!(eval(&time(None, None, &["sat"])));
    assert!(eval(&time(None, None, &["mon", "sat"])));
    assert!(!eval(&time(None, None, &["mon", "fri"])));
    // 2026-11-08T06:00Z is still Saturday 22:00 in LA, though Sunday in UTC.
    let e = env();
    assert!(eval_at(&e, &time(None, None, &["sat"]), "2026-11-08T06:00:00Z").unwrap());
    assert!(!eval_at(&e, &time(None, None, &["sun"]), "2026-11-08T06:00:00Z").unwrap());
}

#[test]
fn and_or_not() {
    let t = tmpl("{{ true }}");
    let f = tmpl("{{ false }}");
    let and = |c: Vec<Condition>| Condition::And {
        conditions: c,
        enabled: true,
    };
    let or = |c: Vec<Condition>| Condition::Or {
        conditions: c,
        enabled: true,
    };
    let not = |c: Vec<Condition>| Condition::Not {
        conditions: c,
        enabled: true,
    };
    assert!(eval(&and(vec![t.clone(), t.clone()])));
    assert!(!eval(&and(vec![t.clone(), f.clone()])));
    assert!(eval(&or(vec![f.clone(), t.clone()])));
    assert!(!eval(&or(vec![f.clone(), f.clone()])));
    assert!(eval(&not(vec![f.clone(), f.clone()])));
    assert!(!eval(&not(vec![f.clone(), t.clone()])));
}

#[test]
fn disabled_is_true_and_skipped_at_any_depth() {
    // The template would fail to render if it were evaluated.
    let broken = Condition::Template {
        value_template: "{{ nope }}".into(),
        enabled: false,
    };
    assert!(eval(&broken));
    let nested = Condition::Or {
        conditions: vec![Condition::And {
            conditions: vec![broken.clone()],
            enabled: true,
        }],
        enabled: true,
    };
    assert!(eval(&nested));
    let mut s = st(&["light.nope"], &["on"]);
    if let Condition::State { enabled, .. } = &mut s {
        *enabled = false;
    }
    assert!(eval(&s));
    let e = env();
    let ctx = EvalCtx {
        states: &*e.states,
        templates: &e.templates,
        vars: &e.vars,
        now: ts(NOON),
        tz: &e.tz,
    };
    assert!(evaluate_all(&[s, broken, tmpl("{{ true }}")], &ctx).unwrap());
    assert!(!evaluate_all(&[tmpl("{{ true }}"), tmpl("{{ false }}")], &ctx).unwrap());
    assert!(evaluate_all(&[], &ctx).unwrap());
}

#[test]
fn validate_reports_bad_templates_times_and_bounds() {
    let e = env();
    assert!(validate(&tmpl("{{ x > 1 }}"), &e.templates).is_empty());
    assert_eq!(validate(&tmpl("{{ x"), &e.templates).len(), 1);
    assert!(
        validate(
            &time(Some("22:00"), Some("06:00:30"), &["mon"]),
            &e.templates
        )
        .is_empty()
    );
    assert_eq!(
        validate(&time(Some("25:00"), Some("nope"), &[]), &e.templates).len(),
        2
    );
    assert_eq!(
        validate(&time(None, None, &["funday"]), &e.templates).len(),
        1
    );
    let nested = Condition::Not {
        conditions: vec![Condition::And {
            conditions: vec![tmpl("{% if %}"), num(&["sensor.t"], None, None)],
            enabled: true,
        }],
        enabled: true,
    };
    assert_eq!(validate(&nested, &e.templates).len(), 2);
}
