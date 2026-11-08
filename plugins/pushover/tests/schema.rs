//! The config schema marks secrets `writeOnly` and tuning fields `x-lar-advanced` (F0b).

use lar_plugin_api::Integration;
use lar_plugin_pushover::Pushover;

fn fields_with(flag: &str) -> Vec<String> {
    let schema = serde_json::to_value(Pushover::default().config_schema()).unwrap();
    let mut names: Vec<String> = schema["properties"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v[flag] == serde_json::json!(true))
        .map(|(k, _)| k.clone())
        .collect();
    names.sort();
    names
}

#[test]
fn secret_and_advanced_fields() {
    assert_eq!(fields_with("writeOnly"), ["token", "user"]);
    assert_eq!(fields_with("x-lar-advanced"), ["api_base"]);
    assert_eq!(Pushover::default().domain(), "pushover");
}
