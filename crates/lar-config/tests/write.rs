//! Tests for writing UI-owned config files.

use lar_config::{
    PluginFile, UI_HEADER, WriteError, load_plugin_text, plugin_file, render_ui_plugin_file,
    set_secrets, write_plugin_file,
};
use serde_json::{Map, Value, json};

fn map(v: Value) -> Map<String, Value> {
    v.as_object().unwrap().clone()
}

fn read(dir: &std::path::Path, rel: &str) -> String {
    std::fs::read_to_string(dir.join(rel)).unwrap()
}

/// Renders, validates through the loader, and parses the loaded text back to JSON.
fn round_trip(values: &Map<String, Value>) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let text = render_ui_plugin_file("demo", values, &[]);
    let cfg = load_plugin_text(dir.path(), "demo", &text).unwrap();
    serde_saphyr::from_str::<Value>(&cfg.text).unwrap()
}

#[test]
fn round_trips_tricky_strings() {
    let tricky = [
        "a: b",
        "#x",
        "\"q\"",
        "'s'",
        "  lead",
        "yes",
        "on",
        "null",
        "~",
        "0123",
        "1e3",
        "é🦀",
        "line1\nline2",
        "back\\slash",
        "",
    ];
    for s in tricky {
        let values = map(json!({ "k": s }));
        assert_eq!(round_trip(&values), Value::Object(values), "string {s:?}");
    }
}

#[test]
fn round_trips_numbers_bools_and_lists() {
    let values = map(json!({
        "int": 42,
        "float": 1.5,
        "yes": true,
        "off": false,
        "list": ["a", "on", "0123", "x: y"],
        "empty": [],
        "weird key": "v",
    }));
    assert_eq!(round_trip(&values), Value::Object(values));
}

#[test]
fn render_starts_with_header_and_follows_map_order() {
    // serde_json's Map iterates in key order here (no `preserve_order` feature).
    let values = map(json!({ "zeta": 1, "alpha": 2 }));
    let text = render_ui_plugin_file("demo", &values, &[]);
    assert!(text.starts_with(UI_HEADER));
    assert_eq!(&text[UI_HEADER.len()..], "alpha: 2\nzeta: 1\n");
}

#[test]
fn secret_field_becomes_secret_line_and_resolves() {
    let dir = tempfile::tempdir().unwrap();
    let values = map(json!({ "topic": "my-topic", "token": "tok: #1" }));
    let text = render_ui_plugin_file("demo", &values, &["token".to_string()]);
    assert!(text.contains("token: !secret demo_token\n"), "{text}");
    assert!(!text.contains("tok: #1"));
    set_secrets(
        dir.path(),
        &[("demo_token".to_string(), "tok: #1".to_string())],
    )
    .unwrap();
    let cfg = load_plugin_text(dir.path(), "demo", &text).unwrap();
    let v: Value = serde_saphyr::from_str(&cfg.text).unwrap();
    assert_eq!(v, json!({ "topic": "my-topic", "token": "tok: #1" }));
}

#[test]
fn set_secrets_creates_private_file() {
    let dir = tempfile::tempdir().unwrap();
    set_secrets(dir.path(), &[("a".to_string(), "one".to_string())]).unwrap();
    assert_eq!(read(dir.path(), "secrets.yaml"), "a: \"one\"\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("secrets.yaml"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn set_secrets_preserves_other_lines() {
    let dir = tempfile::tempdir().unwrap();
    let before = "# my secrets\n\nfirst: \"1\"\nsecond: old # note\n\n# tail comment\nthird: 3\n";
    std::fs::write(dir.path().join("secrets.yaml"), before).unwrap();
    set_secrets(
        dir.path(),
        &[
            ("second".to_string(), "new \"v\"".to_string()),
            ("fourth".to_string(), "4".to_string()),
        ],
    )
    .unwrap();
    assert_eq!(
        read(dir.path(), "secrets.yaml"),
        "# my secrets\n\nfirst: \"1\"\nsecond: \"new \\\"v\\\"\"\n\n# tail comment\nthird: 3\nfourth: \"4\"\n"
    );
}

#[test]
fn set_secrets_does_not_match_prefix_names() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secrets.yaml"), "ab: x\n").unwrap();
    set_secrets(dir.path(), &[("a".to_string(), "y".to_string())]).unwrap();
    assert_eq!(read(dir.path(), "secrets.yaml"), "ab: x\na: \"y\"\n");
}

#[test]
fn set_secrets_refuses_multi_line_values() {
    for before in [
        "k: |\n  line1\n  line2\n",
        "k: >-\n  folded\n",
        "k:\n  indented\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("secrets.yaml"), before).unwrap();
        let err =
            set_secrets(dir.path(), &[("k".to_string(), "SECRETVALUE".to_string())]).unwrap_err();
        assert!(matches!(err, WriteError::Invalid(_)), "{before:?}");
        assert!(!err.to_string().contains("SECRETVALUE"));
        assert_eq!(read(dir.path(), "secrets.yaml"), before, "left untouched");
    }
}

#[test]
fn set_secrets_rejects_bad_names_and_leaves_no_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    assert!(set_secrets(dir.path(), &[("a: b".to_string(), "v".to_string())]).is_err());
    assert!(set_secrets(dir.path(), &[(String::new(), "v".to_string())]).is_err());
    set_secrets(dir.path(), &[("ok".to_string(), "v".to_string())]).unwrap();
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["secrets.yaml"]);
}

#[test]
fn detects_ownership() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        plugin_file(dir.path(), "demo").unwrap(),
        PluginFile::Missing
    );
    std::fs::create_dir(dir.path().join("plugins")).unwrap();
    std::fs::write(dir.path().join("plugins/demo.yaml"), "topic: x\n").unwrap();
    assert_eq!(
        plugin_file(dir.path(), "demo").unwrap(),
        PluginFile::HandWritten
    );
    let text = render_ui_plugin_file("demo", &map(json!({ "topic": "x" })), &[]);
    write_plugin_file(dir.path(), "demo", &text).unwrap();
    assert_eq!(
        plugin_file(dir.path(), "demo").unwrap(),
        PluginFile::UiOwned
    );
    assert!(plugin_file(dir.path(), "../x").is_err());
}

#[test]
fn write_plugin_file_creates_dir_and_replaces() {
    let dir = tempfile::tempdir().unwrap();
    write_plugin_file(dir.path(), "demo", "a: 1\n").unwrap();
    write_plugin_file(dir.path(), "demo", "a: 2\n").unwrap();
    assert_eq!(read(dir.path(), "plugins/demo.yaml"), "a: 2\n");
    assert!(write_plugin_file(dir.path(), "../evil", "x").is_err());
    let n = std::fs::read_dir(dir.path().join("plugins"))
        .unwrap()
        .count();
    assert_eq!(n, 1);
}
