//! The config schema marks secrets `writeOnly` and tuning fields `x-lar-advanced` (F0b).

use lar_plugin_api::Integration;
use lar_plugin_lg_thinq::LgThinq;

fn fields_with(flag: &str) -> Vec<String> {
    let schema = serde_json::to_value(LgThinq::default().config_schema()).unwrap();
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
    assert_eq!(fields_with("writeOnly"), ["access_token"]);
    assert_eq!(fields_with("x-lar-advanced"), ["api_base", "region"]);
    assert_eq!(LgThinq::default().domain(), "lg_thinq");
}
