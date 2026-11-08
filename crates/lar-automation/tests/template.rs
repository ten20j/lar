//! Card T: templates with HA's helpers, as a table of (template, variables, expected result).

use std::sync::Arc;

use jiff::Timestamp;
use lar_automation::{Templates, Vars};
use lar_core::{Bus, FakeClock, StateMachine};
use lar_plugin_api::{Attributes, EntityId};
use serde_json::{Value, json};

/// 2026-11-07 12:00 in Los Angeles (UTC-8), a Saturday.
fn templates() -> Templates {
    let clock = FakeClock::new("2026-11-07T20:00:00Z".parse::<Timestamp>().unwrap());
    let sm = Arc::new(StateMachine::new(Bus::new(), clock.clone()));
    let set = |id: &str, state: &str, attrs: Value| {
        let attrs: Attributes = attrs.as_object().cloned().unwrap_or_default();
        sm.set(&EntityId::new(id).unwrap(), state, attrs).unwrap();
    };
    set(
        "sensor.dishwasher_operation_state",
        "run",
        json!({"friendly_name": "Dishwasher", "level": 3, "tags": ["a", "b"]}),
    );
    set("switch.dishwasher_power", "on", json!({}));
    set(
        "sensor.dryer",
        "unavailable",
        json!({"friendly_name": "Dryer"}),
    );
    set("sensor.washer", "unknown", json!({}));
    set("sensor.temp", "21.5", json!({"unit": "C"}));
    Templates::new(
        clock,
        jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
        sm,
    )
}

fn vars(pairs: &[(&str, Value)]) -> Vars {
    let mut v = Vars::new();
    for (k, val) in pairs {
        v.set(k, val.clone());
    }
    v
}

/// Renders as a string.
#[tokio::test(start_paused = true)]
async fn render_str_table() {
    let t = templates();
    let alarm = vars(&[(
        "ids",
        json!(["sensor.dishwasher_operation_state", "sensor.dryer"]),
    )]);
    let cases: Vec<(&str, Vars, &str)> = vec![
        ("{{ now() }}", Vars::new(), "2026-11-07T12:00:00-08:00"),
        ("{{ now().hour }}", Vars::new(), "12"),
        ("{{ now().minute }}:{{ now().second }}", Vars::new(), "0:0"),
        (
            "{{ now().year }}-{{ now().month }}-{{ now().day }}",
            Vars::new(),
            "2026-11-7",
        ),
        // Saturday: Monday is 0, so 5; isoweekday is 6.
        (
            "{{ now().weekday }} {{ now().isoweekday }}",
            Vars::new(),
            "5 6",
        ),
        (
            "{{ now().isoformat() }}",
            Vars::new(),
            "2026-11-07T12:00:00-08:00",
        ),
        (
            "{{ now().strftime('%H:%M on %Y-%m-%d') }}",
            Vars::new(),
            "12:00 on 2026-11-07",
        ),
        ("{{ now().timestamp() }}", Vars::new(), "1794081600.0"),
        (
            "{{ today_at('08:30') }}",
            Vars::new(),
            "2026-11-07T08:30:00-08:00",
        ),
        (
            "{{ today_at('23:59:30') }}",
            Vars::new(),
            "2026-11-07T23:59:30-08:00",
        ),
        ("{{ now() > today_at('08:00') }}", Vars::new(), "True"),
        ("{{ now() < today_at('08:00') }}", Vars::new(), "False"),
        ("{{ as_timestamp(now()) }}", Vars::new(), "1794081600.0"),
        (
            "{{ as_timestamp('2026-11-07T20:00:00Z') }}",
            Vars::new(),
            "1794081600.0",
        ),
        (
            "{{ as_timestamp('2026-11-07T12:00:00-08:00') }}",
            Vars::new(),
            "1794081600.0",
        ),
        (
            "{{ as_timestamp(today_at('13:00')) - as_timestamp(now()) }}",
            Vars::new(),
            "3600.0",
        ),
        (
            "{{ states('sensor.dishwasher_operation_state') }}",
            Vars::new(),
            "run",
        ),
        ("{{ states('sensor.nope') }}", Vars::new(), "unknown"),
        ("{{ states.sensor.temp.state }}", Vars::new(), "21.5"),
        (
            "{{ states.sensor.dishwasher_operation_state.name }}",
            Vars::new(),
            "Dishwasher",
        ),
        ("{{ states.sensor.temp.name }}", Vars::new(), "temp"),
        (
            "{{ states.sensor.temp.entity_id }} {{ states.sensor.temp.domain }} {{ states.sensor.temp.object_id }}",
            Vars::new(),
            "sensor.temp sensor temp",
        ),
        ("{{ states.sensor.temp.attributes.unit }}", Vars::new(), "C"),
        (
            "{{ states.sensor.temp.last_changed.hour }}",
            Vars::new(),
            "12",
        ),
        (
            "{{ states.sensor.temp.last_updated }}",
            Vars::new(),
            "2026-11-07T12:00:00-08:00",
        ),
        ("{{ states.sensor.nope is defined }}", Vars::new(), "False"),
        ("{{ states.sensor | length }}", Vars::new(), "4"),
        (
            "{{ is_state('switch.dishwasher_power', 'on') }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ is_state('switch.dishwasher_power', 'off') }}",
            Vars::new(),
            "False",
        ),
        (
            "{{ is_state('switch.dishwasher_power', ['off', 'on']) }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ is_state('switch.dishwasher_power', ['off', 'idle']) }}",
            Vars::new(),
            "False",
        ),
        ("{{ is_state('switch.nope', 'on') }}", Vars::new(), "False"),
        (
            "{{ 'switch.dishwasher_power' | is_state('on') }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ state_attr('sensor.dishwasher_operation_state', 'friendly_name') }}",
            Vars::new(),
            "Dishwasher",
        ),
        (
            "{{ state_attr('sensor.dishwasher_operation_state', 'level') + 1 }}",
            Vars::new(),
            "4",
        ),
        (
            "{{ state_attr('sensor.dishwasher_operation_state', 'tags') | join('+') }}",
            Vars::new(),
            "a+b",
        ),
        (
            "{{ state_attr('sensor.dishwasher_operation_state', 'nope') is none }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ state_attr('sensor.nope', 'x') is none }}",
            Vars::new(),
            "True",
        ),
        ("{{ 'sensor.temp' | state_attr('unit') }}", Vars::new(), "C"),
        (
            "{{ is_state_attr('sensor.dishwasher_operation_state', 'level', 3) }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ is_state_attr('sensor.dishwasher_operation_state', 'level', 4) }}",
            Vars::new(),
            "False",
        ),
        (
            "{{ is_state_attr('sensor.temp', 'unit', 'C') }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ is_state_attr('sensor.temp', 'missing', none) }}",
            Vars::new(),
            "False",
        ),
        (
            "{{ is_state_attr('sensor.nope', 'unit', 'C') }}",
            Vars::new(),
            "False",
        ),
        ("{{ has_value('sensor.temp') }}", Vars::new(), "True"),
        ("{{ has_value('sensor.dryer') }}", Vars::new(), "False"),
        ("{{ has_value('sensor.washer') }}", Vars::new(), "False"),
        ("{{ has_value('sensor.nope') }}", Vars::new(), "False"),
        ("{{ 'sensor.temp' | has_value }}", Vars::new(), "True"),
        // The alarm automation's list handling.
        (
            "{{ ids | map('state_attr', 'friendly_name') | join(', ') | default('Unknown') }}",
            alarm,
            "Dishwasher, Dryer",
        ),
        (
            "{{ [] | map('state_attr', 'friendly_name') | join(', ') | default('Unknown') }}",
            Vars::new(),
            "",
        ),
        ("{{ nope | default('Unknown') }}", Vars::new(), "Unknown"),
        (
            "{{ ['sensor.temp', 'sensor.dryer'] | select('has_value') | list | length }}",
            Vars::new(),
            "1",
        ),
        // float / int / iif.
        ("{{ 'abc' | float(1.5) }}", Vars::new(), "1.5"),
        ("{{ 'abc' | float(default=2.5) }}", Vars::new(), "2.5"),
        ("{{ '3.25' | float(0) }}", Vars::new(), "3.25"),
        (
            "{{ states('sensor.temp') | float(0) + 1 }}",
            Vars::new(),
            "22.5",
        ),
        (
            "{{ states('sensor.dryer') | float(-1) }}",
            Vars::new(),
            "-1",
        ),
        ("{{ 'abc' | int(7) }}", Vars::new(), "7"),
        ("{{ '12' | int(0) }}", Vars::new(), "12"),
        ("{{ '3.7' | int(0) }}", Vars::new(), "3"),
        ("{{ 4.9 | int(0) }}", Vars::new(), "4"),
        ("{{ true | iif('yes', 'no') }}", Vars::new(), "yes"),
        ("{{ false | iif('yes', 'no') }}", Vars::new(), "no"),
        (
            "{{ is_state('switch.dishwasher_power', 'on') | iif('on', 'off') }}",
            Vars::new(),
            "on",
        ),
        ("{{ none | iif('yes', 'no') }}", Vars::new(), "no"),
        (
            "{{ none | iif('yes', 'no', 'maybe') }}",
            Vars::new(),
            "maybe",
        ),
        // The two §5.11 wait templates.
        (
            "{{ is_state('sensor.dishwasher_operation_state', 'run') }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ states('sensor.dishwasher_operation_state') not in ['unavailable', 'unknown'] }}",
            Vars::new(),
            "True",
        ),
        (
            "{{ states('sensor.dryer') not in ['unavailable', 'unknown'] }}",
            Vars::new(),
            "False",
        ),
        // Variables.
        (
            "{{ repeat.index >= 3 }}",
            vars(&[("repeat", json!({"index": 3}))]),
            "True",
        ),
        (
            "{{ repeat.index >= 3 }}",
            vars(&[("repeat", json!({"index": 2}))]),
            "False",
        ),
        (
            "{{ is_state('sensor.dishwasher_operation_state', 'run') or repeat.index >= 3 }}",
            vars(&[("repeat", json!({"index": 1}))]),
            "True",
        ),
        (
            "{{ not wait.completed }}",
            vars(&[("wait", json!({"completed": false}))]),
            "True",
        ),
        (
            "{{ trigger.platform }}",
            vars(&[("trigger", json!({"platform": "manual"}))]),
            "manual",
        ),
    ];
    for (src, v, want) in cases {
        match t.render_str(src, &v) {
            Ok(got) => assert_eq!(got, want, "{src}"),
            Err(e) => panic!("{src}: {e}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn errors_are_reported_not_swallowed() {
    let t = templates();
    let v = vars(&[("trigger", json!({"platform": "manual"}))]);
    for bad in [
        "{{ nope }}",
        "{{ trigger.missing }}",
        "{{ states.sensor.nope.state }}",
        "{{ today_at('25:00') }}",
        "{{ today_at('noon') }}",
        "{{ as_timestamp('garbage') }}",
        "{{ 'abc' | float }}",
        "{{ 'abc' | int }}",
        "{{ now().nope }}",
        "{{ unclosed",
    ] {
        assert!(t.render_str(bad, &v).is_err(), "{bad}");
    }
    // `as_timestamp` with a default falls back instead of failing.
    assert_eq!(
        t.render_str("{{ as_timestamp('garbage', 0) }}", &v)
            .unwrap(),
        "0"
    );
}

#[tokio::test(start_paused = true)]
async fn now_follows_the_clock_in_the_home_zone() {
    // 03:30 UTC on Nov 8 is 19:30 on Nov 7 in Los Angeles.
    let clock = FakeClock::new("2026-11-08T03:30:00Z".parse::<Timestamp>().unwrap());
    let sm = Arc::new(StateMachine::new(Bus::new(), clock.clone()));
    let t = Templates::new(
        clock,
        jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
        sm,
    );
    let v = Vars::new();
    assert_eq!(t.render_str("{{ now().hour }}", &v).unwrap(), "19");
    assert_eq!(t.render_str("{{ now().day }}", &v).unwrap(), "7");
    assert_eq!(
        t.render_str("{{ today_at('06:00') }}", &v).unwrap(),
        "2026-11-07T06:00:00-08:00"
    );
}

#[tokio::test(start_paused = true)]
async fn render_value_converts_to_native_types() {
    let t = templates();
    let v = vars(&[("p", json!("x")), ("list", json!([1, 2]))]);
    let cases: Vec<(Value, Value)> = vec![
        (json!("{{ 0.7 }}"), json!(0.7)),
        (json!("{{ 1 }}"), json!(1)),
        (json!("{{ -4 }}"), json!(-4)),
        (json!("{{ 2.0 }}"), json!(2.0)),
        (json!("{{ true }}"), json!(true)),
        (json!("{{ True }}"), json!(true)),
        (json!("{{ false }}"), json!(false)),
        (json!("{{ 1 == 2 }}"), json!(false)),
        (json!("{{ none }}"), Value::Null),
        (json!("{{ p }}"), json!("x")),
        (json!("  {{ 5 }}  "), json!(5)),
        (json!("{{ list }}"), json!([1, 2])),
        (json!("{{ {'a': 1} }}"), json!({"a": 1})),
        (json!("{{ ['a', 'b'] }}"), json!(["a", "b"])),
        (
            json!("{{ '[1, 2, {\"a\": null}]' }}"),
            json!([1, 2, {"a": null}]),
        ),
        (json!("{{ '{\"a\": 1}' }}"), json!({"a": 1})),
        (json!("{{ '[not json' }}"), json!("[not json")),
        (json!("{{ 'nan' }}"), json!("nan")),
        (json!("{{ 'inf' }}"), json!("inf")),
        (json!("{{ '007' }}"), json!("007")),
        (
            json!("{{ '12345678901234567890' }}"),
            json!("12345678901234567890"),
        ),
        (json!("{{ p }} and more"), json!("x and more")),
        (
            json!("{{ is_state('switch.dishwasher_power', 'on') }}"),
            json!(true),
        ),
        (json!("{{ states('sensor.temp') | float(0) }}"), json!(21.5)),
        // Strings without template syntax are never converted.
        (json!("1"), json!("1")),
        (json!("true"), json!("true")),
        (json!("none"), json!("none")),
        (json!(" 1 "), json!(" 1 ")),
        // Non-strings pass through.
        (json!(7), json!(7)),
        (json!(null), Value::Null),
        // Recursion through objects and arrays.
        (
            json!({"a": "{{ 1 }}", "b": ["{{ p }}", "{{ 0.5 }}", "plain", 3]}),
            json!({"a": 1, "b": ["x", 0.5, "plain", 3]}),
        ),
    ];
    for (input, want) in cases {
        assert_eq!(t.render_value(&input, &v).unwrap(), want, "{input}");
    }
    assert!(t.render_value(&json!({"a": "{{ nope }}"}), &v).is_err());
}

#[tokio::test(start_paused = true)]
async fn eval_bool_follows_result_as_boolean() {
    let t = templates();
    let v = vars(&[("repeat", json!({"index": 3}))]);
    for yes in [
        "true",
        "True",
        " YES ",
        "on",
        "enable",
        "1",
        "2.5",
        "-1",
        "{{ repeat.index >= 3 }}",
        "{{ is_state('switch.dishwasher_power', 'on') }}",
        "{% if repeat.index == 3 %}yes{% endif %}",
    ] {
        assert!(t.eval_bool(yes, &v).unwrap(), "{yes}");
    }
    for no in [
        "false",
        "no",
        "off",
        "0",
        "0.0",
        "",
        "banana",
        "{{ repeat.index > 3 }}",
        "{{ is_state('switch.dishwasher_power', 'off') }}",
    ] {
        assert!(!t.eval_bool(no, &v).unwrap(), "{no}");
    }
    assert!(t.eval_bool("{{ nope }}", &v).is_err());
}

#[tokio::test(start_paused = true)]
async fn is_template_and_check() {
    let t = templates();
    assert!(Templates::is_template("{{ 1 }}"));
    assert!(Templates::is_template("{% if x %}y{% endif %}"));
    assert!(!Templates::is_template("plain"));
    assert!(t.check("{{ ok }}").is_ok());
    assert!(t.check("{{ is_state('a.b', 'on') }}").is_ok());
    assert!(t.check("{{ unclosed").is_err());
}
