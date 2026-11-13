//! The config of `plugins/airplay.yaml`: parsing, defaults and validation.

use std::path::PathBuf;

use lar_plugin_airplay::{Airplay, Config, entity_id};
use lar_plugin_api::{Integration, PluginConfig};

const EXAMPLE: &str = "\
speakers:
  - name: Kitchen
  - name: Living Room
  - name: Master
    volume: 0.6
  - name: Master Bath
    host: 192.168.68.83
media_dir: media
default_volume: 0.5
max_duration_mins: 30
rediscover_mins: 10
";

fn parse(text: &str) -> Result<Config, String> {
    let config = PluginConfig {
        path: PathBuf::from("plugins/airplay.yaml"),
        text: text.to_string(),
        redact: vec![],
    };
    config.parse::<Config>().map_err(|e| e.to_string())
}

fn base() -> Config {
    parse(EXAMPLE).unwrap()
}

fn speakers(names: &[&str]) -> Config {
    let mut config = base();
    config.speakers = serde_json::from_value(serde_json::Value::Array(
        names
            .iter()
            .map(|n| serde_json::json!({ "name": n }))
            .collect(),
    ))
    .unwrap();
    config
}

#[test]
fn the_example_parses_and_validates() {
    let config = base();
    config.validate().unwrap();
    assert_eq!(config.speakers.len(), 4);
    assert_eq!(config.speakers[2].volume, Some(0.6));
    assert_eq!(config.speakers[3].host.as_deref(), Some("192.168.68.83"));
    assert_eq!(config.speakers[0].host, None);
}

#[test]
fn defaults_apply() {
    let config = parse("speakers:\n  - name: Kitchen\n").unwrap();
    assert_eq!(config.media_dir, "media");
    assert_eq!(config.default_volume, 0.5);
    assert_eq!(config.max_duration_mins, 30);
    assert_eq!(config.rediscover_mins, 10);
    config.validate().unwrap();
}

#[test]
fn speaker_counts_are_limited() {
    let none = speakers(&[]);
    assert!(none.validate().unwrap_err().contains("speakers"));
    let names: Vec<String> = (0..17).map(|i| format!("Room {i}")).collect();
    let too_many = speakers(&names.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(too_many.validate().unwrap_err().contains("speakers"));
    let sixteen = speakers(&names[..16].iter().map(String::as_str).collect::<Vec<_>>());
    sixteen.validate().unwrap();
}

#[test]
fn names_must_be_unique_not_empty_and_have_unique_slugs() {
    let twice = speakers(&["Kitchen", "Kitchen"]);
    assert!(twice.validate().unwrap_err().contains("speakers[1].name"));
    let same_slug = speakers(&["Master Bath", "master-bath"]);
    let error = same_slug.validate().unwrap_err();
    assert!(error.contains("speakers[1].name"), "{error}");
    assert!(error.contains("media_player.master_bath"), "{error}");
    let empty = speakers(&["Kitchen", ""]);
    assert!(empty.validate().unwrap_err().contains("speakers[1].name"));
    let blank = speakers(&["  "]);
    assert!(blank.validate().unwrap_err().contains("speakers[0].name"));
    let symbols = speakers(&["!!!"]);
    assert!(symbols.validate().unwrap_err().contains("speakers[0].name"));
}

#[test]
fn volumes_are_between_zero_and_one() {
    for bad in [1.5f32, -0.1] {
        let mut config = base();
        config.default_volume = bad;
        assert!(config.validate().unwrap_err().contains("default_volume"));
        let mut config = base();
        config.speakers[2].volume = Some(bad);
        assert!(
            config
                .validate()
                .unwrap_err()
                .contains("speakers[2].volume")
        );
    }
    let mut edge = base();
    edge.default_volume = 1.0;
    edge.speakers[2].volume = Some(0.0);
    edge.validate().unwrap();
}

#[test]
fn max_duration_is_one_to_240_minutes() {
    for bad in [0u32, 241] {
        let mut config = base();
        config.max_duration_mins = bad;
        assert!(config.validate().unwrap_err().contains("max_duration_mins"));
    }
    for good in [1u32, 240] {
        let mut config = base();
        config.max_duration_mins = good;
        config.validate().unwrap();
    }
}

#[test]
fn hosts_are_names_or_addresses_with_an_optional_port() {
    for bad in ["a:b:c", "x:0", "x:70000", "http://x", "", "x:"] {
        let mut config = base();
        config.speakers[3].host = Some(bad.to_string());
        let error = config.validate().unwrap_err();
        assert!(error.contains("speakers[3].host"), "{bad}: {error}");
    }
    for good in [
        "homepod",
        "homepod.local",
        "homepod.local:7000",
        "10.0.0.5",
        "10.0.0.5:7000",
        "::1",
        "[::1]:7000",
    ] {
        let mut config = base();
        config.speakers[3].host = Some(good.to_string());
        config.validate().unwrap_or_else(|e| panic!("{good}: {e}"));
    }
}

#[test]
fn unknown_fields_are_rejected_and_named() {
    let error = parse("speakers:\n  - name: Kitchen\nvolume: 0.5\n").unwrap_err();
    assert!(error.contains("volume"), "{error}");
    let error = parse("speakers:\n  - name: Kitchen\n    colour: red\n").unwrap_err();
    assert!(error.contains("colour"), "{error}");
}

#[test]
fn entity_ids_follow_the_name() {
    assert_eq!(
        entity_id("Master Bath").as_str(),
        "media_player.master_bath"
    );
    assert_eq!(entity_id("Kitchen").to_string(), "media_player.kitchen");
}

#[test]
fn the_plugin_has_a_domain_and_a_schema() {
    let plugin = Airplay::default();
    assert_eq!(plugin.domain(), "airplay");
    let schema = serde_json::to_value(plugin.config_schema()).unwrap();
    assert!(schema["properties"]["speakers"].is_object());
}
