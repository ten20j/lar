//! The config schema marks the credential `writeOnly` and tuning fields `x-lar-advanced` (F0).

use lar_plugin_api::Integration;
use lar_plugin_dyson::Dyson;
use serde_json::Value;

fn schema() -> Value {
    serde_json::to_value(Dyson::default().config_schema()).unwrap()
}

/// Names of `props` whose schema carries `flag: true`.
fn flagged(props: &Value, flag: &str) -> Vec<String> {
    let mut names: Vec<String> = props
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v[flag] == Value::Bool(true))
        .map(|(k, _)| k.clone())
        .collect();
    names.sort();
    names
}

/// The `properties` of the schema `$ref`'d by `devices.items`.
fn device_props(root: &Value) -> Value {
    let items = &root["properties"]["devices"]["items"];
    let target = match items["$ref"].as_str() {
        Some(r) => {
            let pointer = r.strip_prefix('#').expect("local $ref");
            root.pointer(pointer).expect("$ref resolves").clone()
        }
        None => items.clone(),
    };
    target["properties"].clone()
}

#[test]
fn credential_is_write_only() {
    let root = schema();
    assert_eq!(flagged(&device_props(&root), "writeOnly"), ["credential"]);
    assert_eq!(
        flagged(&root["properties"], "writeOnly"),
        Vec::<String>::new()
    );
}

#[test]
fn tuning_fields_are_advanced() {
    let root = schema();
    assert_eq!(
        flagged(&root["properties"], "x-lar-advanced"),
        ["environment_interval_secs", "mqtt_version"]
    );
    assert_eq!(flagged(&device_props(&root), "x-lar-advanced"), ["port"]);
    assert_eq!(Dyson::default().domain(), "dyson");
}
