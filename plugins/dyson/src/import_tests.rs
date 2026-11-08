//! Tests of the import logic (card IM).

use jiff::civil::date;

use crate::config::{DysonConfig, TemperatureUnit};
use crate::import::*;

const ENTRIES: &str = r#"{
  "version": 1,
  "key": "core.config_entries",
  "data": {"entries": [
    {"domain": "hue", "title": "Hue", "data": {"host": "1.2.3.4"}},
    {"domain": "dyson_local", "title": "Evelyn's Room", "disabled_by": null,
     "data": {"serial": "AB1-US-ABC1234A", "credential": "cred-one-SECRET", "device_type": "455A",
              "name": "Evelyn's Room", "host": "192.168.68.61"}},
    {"domain": "dyson_local", "title": "Office",
     "data": {"serial": "CD2-US-DEF5678B", "credential": "cred-two-SECRET", "device_type": "455",
              "name": "Office", "host": ""}},
    {"domain": "dyson_local", "title": "me@example.com",
     "data": {"auth": "token-SECRET", "region": "US"}},
    {"domain": "dyson_local", "title": "Den", "disabled_by": "user",
     "data": {"serial": "EF3-US-GHI9012C", "credential": "cred-three-SECRET", "device_type": "455",
              "name": "Den", "host": "192.168.68.63"}},
    {"domain": "dyson_local", "title": "Fan",
     "data": {"serial": "GH4-US-JKL3456D", "credential": "cred-four-SECRET", "device_type": "438",
              "name": "Fan"}}
  ]}
}"#;

fn dev(name: &str, serial: &str, host: Option<&str>) -> ImportedDevice {
    ImportedDevice {
        name: name.into(),
        serial: serial.into(),
        credential: format!("cred-{serial}-SECRET"),
        product_type: "455".into(),
        host: host.map(Into::into),
    }
}

#[test]
fn reads_ha_config_entries() {
    let (devices, notes) = from_ha_config_entries(ENTRIES).unwrap();
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[0].name, "Evelyn's Room");
    assert_eq!(devices[0].serial, "AB1-US-ABC1234A");
    assert_eq!(devices[0].credential, "cred-one-SECRET");
    assert_eq!(devices[0].product_type, "455");
    assert_eq!(devices[0].host.as_deref(), Some("192.168.68.61"));
    assert_eq!(devices[1].name, "Office");
    assert_eq!(devices[1].host, None);
    assert_eq!(devices[2].name, "Den");
    assert_eq!(notes.len(), 3, "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("cloud account")));
    assert!(
        notes
            .iter()
            .any(|n| n.contains("Den") && n.contains("disabled"))
    );
    assert!(notes.iter().any(|n| n.contains("438")));
    for n in &notes {
        assert!(!n.contains("SECRET"), "{n}");
    }
}

#[test]
fn no_dyson_devices_is_an_error() {
    let only_cloud =
        r#"{"data":{"entries":[{"domain":"dyson_local","title":"x","data":{"auth":"t-SECRET"}}]}}"#;
    assert!(from_ha_config_entries(only_cloud).is_err());
    assert!(from_ha_config_entries(r#"{"data":{"entries":[]}}"#).is_err());
    assert!(from_ha_config_entries(r#"{"nope":1}"#).is_err());
    let err = from_ha_config_entries("{ credential: \"cred-SECRET\" ").unwrap_err();
    assert!(!err.contains("SECRET"), "{err}");
}

#[test]
fn libdyson_wifi_vector() {
    let d = from_wifi(
        "DYSON-SZ1-AU-MMZ2666D-455A",
        "sgrjjnsk01",
        "Office",
        "192.168.68.62",
    )
    .unwrap();
    assert_eq!(d.serial, "SZ1-AU-MMZ2666D");
    assert_eq!(d.product_type, "455");
    assert_eq!(
        d.credential,
        "sJKBwMhAGU9nAfdiHh4cXXCAm2E+YYPXGU6xp1NFcxX86f7NcRzs75QwCreZKt1SF1dQ9JoCrgj1bSsduaDcZA=="
    );
    assert_eq!(d.host.as_deref(), Some("192.168.68.62"));
    let plain = from_wifi("DYSON-SZ1-AU-MMZ2666D-455", "x", "A", "h").unwrap();
    assert_eq!(plain.product_type, "455");
}

#[test]
fn bad_ssids_are_errors() {
    for ssid in [
        "DYSON-XX-455",
        "NETGEAR",
        "DYSON-sz1-au-mmz2666d-455A",
        "DYSON-SZ1-AU-MMZ2666D-45",
        "DYSON-SZ1-AU-MMZ2666D-455a",
        "DYSON-SZ1-AU-MMZ2666D",
    ] {
        let err = from_wifi(ssid, "secret-pass-SECRET", "Office", "h").unwrap_err();
        assert!(!err.contains("SECRET"), "{err}");
    }
    assert!(from_wifi("DYSON-SZ1-AU-MMZ2666D-455A", "p", " ", "h").is_err());
    assert!(from_wifi("DYSON-SZ1-AU-MMZ2666D-455A", "p", "n", " ").is_err());
    assert!(from_wifi("DYSON-SZ1-AU-MMZ2666D-455A", "", "n", "h").is_err());
}

#[test]
fn base64_pads_every_length() {
    let d = |p: &str| {
        from_wifi("DYSON-SZ1-AU-MMZ2666D-455", p, "n", "h")
            .unwrap()
            .credential
    };
    // SHA-512 is 64 bytes and 64 % 3 == 1, so the output always ends in two pads.
    assert!(d("a").ends_with("=="));
    assert_eq!(d("a").len(), 88);
}

fn expected_text() -> &'static str {
    "# Imported by `lar import dyson` from HA's core.config_entries on 2026-11-09.\n\
     # Lar's web UI edits this file as text. The credentials are in secrets.yaml.\n\
     temperature_unit: fahrenheit\n\
     devices:\n\
     \x20 - name: \"Evelyn's Room\"\n\
     \x20   serial: \"AB1-US-ABC1234A\"\n\
     \x20   credential: !secret dyson_evelyn_s_room_credential\n\
     \x20   product_type: \"455\"\n\
     \x20   host: \"192.168.68.61\"\n\
     \x20 - name: \"Office\"\n\
     \x20   serial: \"CD2-US-DEF5678B\"\n\
     \x20   credential: !secret dyson_office_credential\n\
     \x20   product_type: \"455\"\n\
     \x20   host: \"\"  # TODO: the Dyson's IP address\n"
}

#[test]
fn render_matches_byte_for_byte() {
    let devices = vec![
        dev("Evelyn's Room", "AB1-US-ABC1234A", Some("192.168.68.61")),
        dev("Office", "CD2-US-DEF5678B", None),
    ];
    let (text, secrets) = render(
        &devices,
        TemperatureUnit::Fahrenheit,
        "HA's core.config_entries",
        date(2026, 11, 9),
    );
    assert_eq!(text, expected_text());
    assert!(text.starts_with(HEADER));
    assert_eq!(
        secrets,
        vec![
            (
                "dyson_evelyn_s_room_credential".to_string(),
                "cred-AB1-US-ABC1234A-SECRET".to_string()
            ),
            (
                "dyson_office_credential".to_string(),
                "cred-CD2-US-DEF5678B-SECRET".to_string()
            ),
        ]
    );
    assert!(!text.contains("SECRET"));
}

/// Parses rendered text the way the plugin does, substituting the `!secret` lines.
fn parse_back(text: &str, secrets: &[(String, String)]) -> DysonConfig {
    let mut text = text.to_string();
    for (name, value) in secrets {
        text = text.replace(
            &format!("!secret {name}"),
            &serde_json::to_string(value).unwrap(),
        );
    }
    lar_plugin_api::PluginConfig {
        path: "plugins/dyson.yaml".into(),
        text,
        redact: vec![],
    }
    .parse()
    .unwrap()
}

#[test]
fn render_round_trips_through_the_config() {
    let devices = vec![
        dev("Evelyn's Room", "AB1-US-ABC1234A", Some("192.168.68.61")),
        dev("The \"Big\" One\\", "CD2-US-DEF5678B", Some("dyson.lan")),
        dev("Office", "EF3-US-GHI9012C", None),
    ];
    let (text, secrets) = render(
        &devices,
        TemperatureUnit::Celsius,
        "a file",
        date(2026, 1, 2),
    );
    assert!(text.contains(r#"name: "The \"Big\" One\\""#), "{text}");
    let cfg = parse_back(&text, &secrets);
    assert_eq!(cfg.temperature_unit, TemperatureUnit::Celsius);
    assert_eq!(from_config(&cfg), devices);
}

#[test]
fn merge_replaces_by_serial_and_keeps_order() {
    let existing = vec![
        dev("A", "AB1-US-ABC1234A", Some("1")),
        dev("B", "CD2-US-DEF5678B", Some("2")),
    ];
    let new = vec![
        dev("New B", "CD2-US-DEF5678B", Some("9")),
        dev("C", "EF3-US-GHI9012C", None),
    ];
    let merged = merge(existing, new);
    let names: Vec<_> = merged.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["A", "New B", "C"]);
    assert_eq!(merged[1].host.as_deref(), Some("9"));
}

#[test]
fn secret_names_come_from_the_slug() {
    assert_eq!(secret_name("Office"), "dyson_office_credential");
    assert_eq!(
        secret_name("Evelyn's Room"),
        "dyson_evelyn_s_room_credential"
    );
}

#[test]
fn debug_hides_the_credential() {
    let d = dev("Office", "AB1-US-ABC1234A", Some("h"));
    let shown = format!("{d:?} {:?}", vec![d.clone()]);
    assert!(!shown.contains("SECRET"), "{shown}");
    assert!(shown.contains("<redacted>"));
}
