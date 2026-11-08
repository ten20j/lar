//! Tests of the protocol and entity model (card DM).

use jiff::Timestamp;
use lar_plugin_api::{Attributes, EntityId};
use serde_json::{Value, json};

use crate::config::TemperatureUnit::{self, Celsius, Fahrenheit};
use crate::entities::{Ids, Role, command, render};
use crate::protocol::{
    Applied, DeviceState, command_topic, mqtt_time, request_current_state, request_environment,
    state_set, status_topic,
};

fn t0() -> Timestamp {
    "2026-11-08T14:45:00Z".parse().unwrap()
}

fn t1() -> Timestamp {
    "2026-11-08T14:46:00Z".parse().unwrap()
}

fn state(product: &[(&str, &str)], env: &[(&str, &str)]) -> DeviceState {
    let mut s = DeviceState::default();
    for (k, v) in product {
        s.product.insert(k.to_string(), v.to_string());
    }
    for (k, v) in env {
        s.env.insert(k.to_string(), v.to_string());
    }
    s
}

fn ids() -> Ids {
    Ids::new("office").unwrap()
}

fn rendered(
    s: &DeviceState,
    connected: bool,
    unit: TemperatureUnit,
) -> Vec<(EntityId, String, Attributes)> {
    render(&ids(), "Office", s, connected, Some("timed out"), unit)
}

fn get<'a>(r: &'a [(EntityId, String, Attributes)], id: &EntityId) -> (&'a str, &'a Attributes) {
    let e = r.iter().find(|(i, _, _)| i == id).unwrap();
    (&e.1, &e.2)
}

fn f(v: Result<Vec<(&'static str, String)>, String>) -> Vec<(String, String)> {
    v.unwrap()
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
    p.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn apply_current_state_fills_product() {
    let mut s = DeviceState::default();
    let msg = br#"{"msg":"CURRENT-STATE","time":"x","product-state":{"fmod":"FAN","fnsp":"0004"}}"#;
    assert_eq!(s.apply(msg, t0()), Ok(Applied::State));
    assert_eq!(s.product("fmod"), Some("FAN"));
    assert_eq!(s.product("fnsp"), Some("0004"));
    assert_eq!(s.state_seen, Some(t0()));
    assert_eq!(s.env_seen, None);
}

#[test]
fn apply_state_change_merges_new_values_and_keeps_others() {
    let mut s = state(&[("fmod", "FAN"), ("hmod", "HEAT"), ("nmod", "OFF")], &[]);
    let msg =
        br#"{"msg":"STATE-CHANGE","product-state":{"hmod":["HEAT","OFF"],"fnsp":["0001","0009"]}}"#;
    assert_eq!(s.apply(msg, t1()), Ok(Applied::State));
    assert_eq!(s.product("hmod"), Some("OFF"));
    assert_eq!(s.product("fnsp"), Some("0009"));
    assert_eq!(s.product("fmod"), Some("FAN"));
    assert_eq!(s.product("nmod"), Some("OFF"));
    assert_eq!(s.state_seen, Some(t1()));
}

#[test]
fn apply_environment_other_and_bad() {
    let mut s = DeviceState::default();
    let env =
        br#"{"msg":"ENVIRONMENTAL-CURRENT-SENSOR-DATA","data":{"tact":"2930","hact":"0045"}}"#;
    assert_eq!(s.apply(env, t0()), Ok(Applied::Environment));
    assert_eq!(s.env("tact"), Some("2930"));
    assert_eq!(s.env_seen, Some(t0()));
    assert_eq!(s.state_seen, None);
    assert_eq!(s.apply(br#"{"msg":"HELLO"}"#, t1()), Ok(Applied::Ignored));
    assert_eq!(s.env_seen, Some(t0()));
    assert!(s.apply(b"not json", t1()).is_err());
    assert!(s.apply(br#"{"msg":"CURRENT-STATE"}"#, t1()).is_err());
}

#[test]
fn libdyson_fixtures() {
    let mut s = DeviceState::default();
    let msg = br#"{"msg":"CURRENT-STATE","product-state":{"fmod":"FAN","fnsp":"0004","oson":"OFF","nmod":"OFF","hmod":"HEAT","hsta":"HEAT","hmax":"2805","tilt":"OK"}}"#;
    s.apply(msg, t0()).unwrap();
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &ids().climate);
    assert_eq!(st, "heat");
    assert_eq!(a["hvac_action"], "heating");
    assert_eq!(a["temperature"], 8);
    let change = br#"{"msg":"STATE-CHANGE","product-state":{"hmax":["2805","2755"],"hmod":["HEAT","OFF"],"hsta":["HEAT","OFF"],"tilt":["OK","TILT"]}}"#;
    s.apply(change, t1()).unwrap();
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &ids().climate);
    assert_eq!(st, "cool");
    assert_eq!(a["hvac_action"], "cooling");
    assert_eq!(a["temperature"], 3);
    assert_eq!(get(&r, &ids().tilt).0, "on");
}

#[test]
fn fixture_files_render_without_unknown_product_entities() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return; // L0 hasn't recorded fixtures yet.
    };
    let ids = ids();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        let mut s = DeviceState::default();
        let kind = s
            .apply(&bytes, t0())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if kind != Applied::State {
            continue;
        }
        let r = render(&ids, "Office", &s, true, None, Celsius);
        for id in [&ids.fan, &ids.climate, &ids.night_mode, &ids.tilt] {
            assert_ne!(get(&r, id).0, "unknown", "{}: {id}", path.display());
        }
    }
}

#[test]
fn temperatures() {
    let s = state(&[("fmod", "FAN"), ("hmax", "2950")], &[("tact", "2930")]);
    let r = rendered(&s, true, Celsius);
    assert_eq!(get(&r, &ids().temperature).0, "19.9");
    assert_eq!(get(&r, &ids().temperature).1["unit_of_measurement"], "°C");
    assert_eq!(get(&r, &ids().climate).1["temperature"], 22);
    assert_eq!(get(&r, &ids().climate).1["current_temperature"], 19.9);
    let r = rendered(&s, true, Fahrenheit);
    assert_eq!(get(&r, &ids().temperature).0, "67.7");
    assert_eq!(get(&r, &ids().temperature).1["unit_of_measurement"], "°F");
    assert_eq!(get(&r, &ids().climate).1["temperature"], 72);
    assert_eq!(get(&r, &ids().climate).1["min_temp"], 34);
    assert_eq!(get(&r, &ids().climate).1["max_temp"], 98);
    assert_eq!(get(&r, &ids().climate).1["temperature_unit"], "°F");

    let s = state(&[("fmod", "FAN")], &[("tact", "2731")]);
    assert_eq!(
        get(&rendered(&s, true, Celsius), &ids().temperature).0,
        "-0.1"
    );

    let s = state(&[("fmod", "FAN")], &[("tact", "OFF")]);
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &ids().temperature);
    assert_eq!(st, "unknown");
    assert_eq!(a["dyson_value"], "OFF");
}

#[test]
fn environment_sensors() {
    let s = state(
        &[("fmod", "FAN")],
        &[("hact", "0045"), ("pact", "0002"), ("vact", "INIT")],
    );
    let r = rendered(&s, true, Celsius);
    let i = ids();
    assert_eq!(get(&r, &i.humidity).0, "45");
    assert_eq!(get(&r, &i.humidity).1["device_class"], "humidity");
    assert_eq!(get(&r, &i.air_quality).0, "2");
    assert_eq!(get(&r, &i.air_quality).1["device_class"], "aqi");
    let (st, a) = get(&r, &i.voc);
    assert_eq!(st, "unknown");
    assert_eq!(a["dyson_value"], "INIT");
    // Never reported.
    assert_eq!(get(&r, &i.temperature).0, "unknown");
    assert!(!get(&r, &i.temperature).1.contains_key("dyson_value"));
}

#[test]
fn fan_rendering() {
    let i = ids();
    let s = state(&[("fmod", "AUTO"), ("fnsp", "AUTO"), ("oson", "ON")], &[]);
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &i.fan);
    assert_eq!(st, "on");
    assert_eq!(a["percentage"], Value::Null);
    assert_eq!(a["preset_mode"], "auto");
    assert_eq!(a["oscillating"], true);
    assert_eq!(a["percentage_step"], 10);
    assert_eq!(a["preset_modes"], json!(["auto"]));

    let s = state(&[("fmod", "OFF"), ("fnsp", "0004")], &[]);
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &i.fan);
    assert_eq!(st, "off");
    assert_eq!(a["percentage"], 0);
    assert_eq!(get(&r, &i.climate).0, "off");
    assert_eq!(get(&r, &i.climate).1["hvac_action"], "off");

    let s = state(&[("fmod", "FAN"), ("fnsp", "0007")], &[]);
    let r = rendered(&s, true, Celsius);
    assert_eq!(get(&r, &i.fan).1["percentage"], 70);
    assert_eq!(get(&r, &i.fan).1["preset_mode"], Value::Null);
}

#[test]
fn climate_idle_and_night_mode() {
    let s = state(
        &[
            ("fmod", "FAN"),
            ("hmod", "HEAT"),
            ("hsta", "OFF"),
            ("nmod", "ON"),
        ],
        &[],
    );
    let r = rendered(&s, true, Celsius);
    assert_eq!(get(&r, &ids().climate).0, "heat");
    assert_eq!(get(&r, &ids().climate).1["hvac_action"], "idle");
    assert_eq!(get(&r, &ids().night_mode).0, "on");
}

#[test]
fn disconnected_and_not_yet_reported() {
    let s = state(&[("fmod", "FAN")], &[]);
    let r = rendered(&s, false, Celsius);
    assert_eq!(r.len(), 9);
    for (id, st, a) in &r {
        if *id == ids().connected {
            assert_eq!(st, "off");
            assert_eq!(a["last_error"], "timed out");
            assert_eq!(a["device_class"], "connectivity");
        } else {
            assert_eq!(st, "unavailable");
            assert_eq!(a.len(), 1);
            assert!(a.contains_key("friendly_name"));
        }
    }
    let r = rendered(&s, true, Celsius);
    let (st, a) = get(&r, &ids().connected);
    assert_eq!(st, "on");
    assert!(!a.contains_key("last_error"));

    let r = rendered(&DeviceState::default(), true, Celsius);
    for id in [&ids().fan, &ids().climate, &ids().night_mode, &ids().tilt] {
        assert_eq!(get(&r, id).0, "unknown");
    }
}

#[test]
fn friendly_names() {
    let r = rendered(&DeviceState::default(), true, Celsius);
    assert_eq!(
        get(&r, &ids().night_mode).1["friendly_name"],
        "Office Night Mode"
    );
    let names: Vec<_> = ids()
        .descs("Office")
        .into_iter()
        .map(|d| d.name.unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Office",
            "Office",
            "Office Night Mode",
            "Office Temperature",
            "Office Humidity",
            "Office Air Quality Index",
            "Office Volatile Organic Compounds Index",
            "Office Tilt",
            "Office Connected",
        ]
    );
}

#[test]
fn ids_and_roles() {
    let i = Ids::new("evelyn_s_room").unwrap();
    let all = [
        (&i.fan, "fan.evelyn_s_room", Role::Fan),
        (&i.climate, "climate.evelyn_s_room", Role::Climate),
        (
            &i.night_mode,
            "switch.evelyn_s_room_night_mode",
            Role::NightMode,
        ),
        (
            &i.temperature,
            "sensor.evelyn_s_room_temperature",
            Role::Temperature,
        ),
        (&i.humidity, "sensor.evelyn_s_room_humidity", Role::Humidity),
        (
            &i.air_quality,
            "sensor.evelyn_s_room_air_quality_index",
            Role::AirQuality,
        ),
        (
            &i.voc,
            "sensor.evelyn_s_room_volatile_organic_compounds_index",
            Role::Voc,
        ),
        (&i.tilt, "binary_sensor.evelyn_s_room_tilt", Role::Tilt),
        (
            &i.connected,
            "binary_sensor.evelyn_s_room_connected",
            Role::Connected,
        ),
    ];
    for (id, text, role) in all {
        assert_eq!(id.as_str(), text);
        assert_eq!(i.role(id), Some(role));
    }
    assert_eq!(i.role(&EntityId::new("fan.other").unwrap()), None);
    assert_eq!(i.descs("X").len(), 9);
}

fn cmd(
    role: Role,
    action: &str,
    data: Value,
    s: &DeviceState,
    u: TemperatureUnit,
) -> Vec<(String, String)> {
    f(command(role, action, &data, s, u))
}

fn err(role: Role, action: &str, data: Value, u: TemperatureUnit) -> String {
    command(role, action, &data, &DeviceState::default(), u).unwrap_err()
}

#[test]
fn fan_commands() {
    let off = state(&[("fmod", "OFF")], &[]);
    let auto = state(&[("fmod", "AUTO")], &[]);
    let on = Role::Fan;
    assert_eq!(
        cmd(on, "fan.turn_on", json!({}), &off, Celsius),
        pairs(&[("fmod", "FAN")])
    );
    assert_eq!(
        cmd(on, "fan.turn_on", Value::Null, &auto, Celsius),
        pairs(&[("fmod", "AUTO")])
    );
    assert_eq!(
        cmd(
            on,
            "fan.turn_on",
            json!({"preset_mode": "auto"}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "AUTO")])
    );
    assert_eq!(
        cmd(on, "fan.turn_on", json!({"percentage": 35}), &off, Celsius),
        pairs(&[("fmod", "FAN"), ("fnsp", "0004")])
    );
    assert!(err(on, "fan.turn_on", json!({"preset_mode": "x"}), Celsius).contains("auto"));
    assert_eq!(
        cmd(on, "fan.turn_off", json!({}), &auto, Celsius),
        pairs(&[("fmod", "OFF")])
    );
    assert_eq!(
        cmd(
            on,
            "fan.set_percentage",
            json!({"percentage": 35}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("fnsp", "0004")])
    );
    assert_eq!(
        cmd(
            on,
            "fan.set_percentage",
            json!({"percentage": 100}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("fnsp", "0010")])
    );
    assert_eq!(
        cmd(
            on,
            "fan.set_percentage",
            json!({"percentage": 0}),
            &auto,
            Celsius
        ),
        pairs(&[("fmod", "OFF")])
    );
    assert!(
        err(
            on,
            "fan.set_percentage",
            json!({"percentage": 101}),
            Celsius
        )
        .contains("0 to 100")
    );
    assert!(err(on, "fan.set_percentage", json!({}), Celsius).contains("percentage"));
    assert_eq!(
        cmd(
            on,
            "fan.oscillate",
            json!({"oscillating": true}),
            &off,
            Celsius
        ),
        pairs(&[("oson", "ON")])
    );
    assert_eq!(
        cmd(
            on,
            "fan.oscillate",
            json!({"oscillating": false}),
            &off,
            Celsius
        ),
        pairs(&[("oson", "OFF")])
    );
    assert!(
        err(on, "fan.oscillate", json!({"oscillating": "yes"}), Celsius).contains("oscillating")
    );
    assert_eq!(
        cmd(
            on,
            "fan.set_preset_mode",
            json!({"preset_mode": "auto"}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "AUTO")])
    );
    assert!(
        err(
            on,
            "fan.set_preset_mode",
            json!({"preset_mode": "turbo"}),
            Celsius
        )
        .contains("[\"auto\"]")
    );
}

#[test]
fn climate_commands() {
    let off = state(&[("fmod", "OFF")], &[]);
    let fan = state(&[("fmod", "FAN")], &[]);
    let auto = state(&[("fmod", "AUTO")], &[]);
    let c = Role::Climate;
    assert_eq!(
        cmd(c, "climate.turn_on", json!({}), &off, Celsius),
        pairs(&[("fmod", "FAN")])
    );
    assert_eq!(
        cmd(c, "climate.turn_on", json!({}), &auto, Celsius),
        pairs(&[("fmod", "AUTO")])
    );
    assert_eq!(
        cmd(c, "climate.turn_off", json!({}), &fan, Celsius),
        pairs(&[("fmod", "OFF")])
    );
    let heat = json!({"hvac_mode": "heat"});
    assert_eq!(
        cmd(c, "climate.set_hvac_mode", heat.clone(), &off, Celsius),
        pairs(&[("fmod", "FAN"), ("hmod", "HEAT")])
    );
    assert_eq!(
        cmd(
            c,
            "climate.set_hvac_mode",
            heat.clone(),
            &DeviceState::default(),
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("hmod", "HEAT")])
    );
    assert_eq!(
        cmd(c, "climate.set_hvac_mode", heat, &auto, Celsius),
        pairs(&[("hmod", "HEAT")])
    );
    assert_eq!(
        cmd(
            c,
            "climate.set_hvac_mode",
            json!({"hvac_mode": "cool"}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("hmod", "OFF")])
    );
    assert_eq!(
        cmd(
            c,
            "climate.set_hvac_mode",
            json!({"hvac_mode": "cool"}),
            &fan,
            Celsius
        ),
        pairs(&[("hmod", "OFF")])
    );
    assert_eq!(
        cmd(
            c,
            "climate.set_hvac_mode",
            json!({"hvac_mode": "off"}),
            &fan,
            Celsius
        ),
        pairs(&[("fmod", "OFF")])
    );
    let e = err(
        c,
        "climate.set_hvac_mode",
        json!({"hvac_mode": "dry"}),
        Celsius,
    );
    assert!(e.contains("off") && e.contains("heat") && e.contains("cool"));
    assert!(err(c, "climate.set_hvac_mode", json!({}), Celsius).contains("hvac_mode"));
}

#[test]
fn set_temperature_commands() {
    let off = state(&[("fmod", "OFF")], &[]);
    let fan = state(&[("fmod", "FAN")], &[]);
    let c = Role::Climate;
    let st = "climate.set_temperature";
    assert_eq!(
        cmd(c, st, json!({"temperature": 70}), &fan, Fahrenheit),
        pairs(&[("hmod", "HEAT"), ("hmax", "2941")])
    );
    assert_eq!(
        cmd(c, st, json!({"temperature": 30}), &fan, Celsius),
        pairs(&[("hmod", "HEAT"), ("hmax", "3030")])
    );
    assert_eq!(
        cmd(c, st, json!({"temperature": 1}), &fan, Celsius),
        pairs(&[("hmod", "HEAT"), ("hmax", "2740")])
    );
    assert_eq!(
        cmd(c, st, json!({"temperature": 37}), &fan, Celsius),
        pairs(&[("hmod", "HEAT"), ("hmax", "3100")])
    );
    let e = err(c, st, json!({"temperature": 0}), Celsius);
    assert!(
        e.contains("1") && e.contains("37") && e.contains("°C"),
        "{e}"
    );
    let e = err(c, st, json!({"temperature": 99}), Fahrenheit);
    assert!(
        e.contains("34") && e.contains("98") && e.contains("°F"),
        "{e}"
    );
    assert!(err(c, st, json!({}), Celsius).contains("temperature"));
    assert!(err(c, st, json!({"temperature": "warm"}), Celsius).contains("temperature"));
    // With a mode: that mode's fields, then hmax; hmod HEAT only for heat.
    assert_eq!(
        cmd(
            c,
            st,
            json!({"temperature": 22, "hvac_mode": "cool"}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("hmod", "OFF"), ("hmax", "2950")])
    );
    assert_eq!(
        cmd(
            c,
            st,
            json!({"temperature": 22, "hvac_mode": "cool"}),
            &fan,
            Celsius
        ),
        pairs(&[("hmod", "OFF"), ("hmax", "2950")])
    );
    assert_eq!(
        cmd(
            c,
            st,
            json!({"temperature": 22, "hvac_mode": "heat"}),
            &off,
            Celsius
        ),
        pairs(&[("fmod", "FAN"), ("hmod", "HEAT"), ("hmax", "2950")])
    );
    assert_eq!(
        cmd(
            c,
            st,
            json!({"temperature": 22, "hvac_mode": "off"}),
            &fan,
            Celsius
        ),
        pairs(&[("fmod", "OFF"), ("hmax", "2950")])
    );
    assert!(
        err(
            c,
            st,
            json!({"temperature": 22, "hvac_mode": "dry"}),
            Celsius
        )
        .contains("heat")
    );
}

#[test]
fn switch_commands_and_unsupported() {
    let s = DeviceState::default();
    assert_eq!(
        cmd(Role::NightMode, "switch.turn_on", json!({}), &s, Celsius),
        pairs(&[("nmod", "ON")])
    );
    assert_eq!(
        cmd(Role::NightMode, "switch.turn_off", json!({}), &s, Celsius),
        pairs(&[("nmod", "OFF")])
    );
    assert!(err(Role::Tilt, "switch.turn_on", json!({}), Celsius).contains("does not support"));
    assert!(err(Role::Fan, "climate.turn_on", json!({}), Celsius).contains("does not support"));
    assert!(
        err(Role::Climate, "fan.set_percentage", json!({}), Celsius).contains("does not support")
    );
    assert!(err(Role::NightMode, "fan.turn_on", json!({}), Celsius).contains("does not support"));
}

#[test]
fn message_builders() {
    assert_eq!(
        String::from_utf8(state_set(t0(), &[("hmod", "OFF".to_string())])).unwrap(),
        r#"{"msg":"STATE-SET","time":"2026-11-08T14:45:00Z","mode-reason":"LAPP","data":{"hmod":"OFF"}}"#
    );
    assert_eq!(
        String::from_utf8(state_set(
            t0(),
            &[("fmod", "FAN".into()), ("fnsp", "0004".into())]
        ))
        .unwrap(),
        r#"{"msg":"STATE-SET","time":"2026-11-08T14:45:00Z","mode-reason":"LAPP","data":{"fmod":"FAN","fnsp":"0004"}}"#
    );
    assert_eq!(
        String::from_utf8(request_current_state(t0())).unwrap(),
        r#"{"msg":"REQUEST-CURRENT-STATE","time":"2026-11-08T14:45:00Z"}"#
    );
    assert_eq!(
        String::from_utf8(request_environment(t0())).unwrap(),
        r#"{"msg":"REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA","time":"2026-11-08T14:45:00Z"}"#
    );
    assert_eq!(mqtt_time(t0()), "2026-11-08T14:45:00Z");
    assert_eq!(
        status_topic("455", "AB1-US-ABC1234A"),
        "455/AB1-US-ABC1234A/status/current"
    );
    assert_eq!(
        command_topic("455", "AB1-US-ABC1234A"),
        "455/AB1-US-ABC1234A/command"
    );
}
