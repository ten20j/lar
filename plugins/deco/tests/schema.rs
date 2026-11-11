//! The config: parsing, defaults, validation (Phase 4 plan section 5.3), and the schema flags (F0).

use std::path::PathBuf;

use lar_plugin_api::{Integration, PluginConfig};
use lar_plugin_deco::{Deco, DecoConfig, validate};
use serde_json::Value;

const SECRET: &str = "owner-pass-1234";

fn parse(text: &str) -> Result<DecoConfig, lar_plugin_api::PluginError> {
    PluginConfig {
        path: PathBuf::from("plugins/deco.yaml"),
        text: text.to_string(),
        redact: vec![SECRET.to_string()],
    }
    .parse::<DecoConfig>()
}

fn base(extra: &str) -> String {
    format!("host: 192.168.68.1\npassword: {SECRET}\n{extra}")
}

const PEOPLE: &str = "people:\n  - name: Jim\n    macs: [AA-BB-CC-DD-EE-01]\n  - name: Stacy\n    macs: [\"aa:bb:cc:dd:ee:02\", \"AABBCCDDEE03\"]\n    adult: true\n  - name: Halmi\n    macs: [aa:bb:cc:dd:ee:04]\n    adult: false\n";

fn invalid(text: &str) -> String {
    let mut cfg = match parse(text) {
        Ok(c) => c,
        Err(e) => return e.to_string(),
    };
    let msg = validate(&mut cfg).unwrap_err().to_string();
    assert!(!msg.contains(SECRET), "password leaked: {msg}");
    msg
}

#[test]
fn a_full_example_parses() {
    let text = format!(
        "host: http://192.168.68.1/\npassword: {SECRET}\nusername: admin\n{PEOPLE}poll_interval_secs: 20\nconsider_home_secs: 300\noutage_secs: 900\ndevice_list_interval_secs: 1200\nrequest_timeout_secs: 5\n"
    );
    let mut cfg = parse(&text).unwrap();
    validate(&mut cfg).unwrap();
    assert_eq!(cfg.people.len(), 3);
    assert!(!cfg.people[2].adult);
    assert_eq!(cfg.poll_interval_secs, 20);
    assert_eq!(cfg.request_timeout_secs, 5);
}

#[test]
fn defaults_are_as_documented() {
    let cfg = parse(&base("")).unwrap();
    assert_eq!(cfg.username, "admin");
    assert!(cfg.people.is_empty());
    assert_eq!(cfg.poll_interval_secs, 30);
    assert_eq!(cfg.consider_home_secs, 600);
    assert_eq!(cfg.outage_secs, 600);
    assert_eq!(cfg.device_list_interval_secs, 600);
    assert_eq!(cfg.request_timeout_secs, 10);
    let cfg = parse(&base(PEOPLE)).unwrap();
    assert!(cfg.people[0].adult, "adult defaults to true");
    let mut cfg = parse(&base("")).unwrap();
    validate(&mut cfg).expect("an empty people list is valid");
}

#[test]
fn validate_normalises_host_and_macs() {
    let mut cfg = parse(&base(PEOPLE)).unwrap();
    validate(&mut cfg).unwrap();
    assert_eq!(cfg.host, "http://192.168.68.1");
    assert_eq!(cfg.people[0].macs, ["aa:bb:cc:dd:ee:01"]);
    assert_eq!(
        cfg.people[1].macs,
        ["aa:bb:cc:dd:ee:02", "aa:bb:cc:dd:ee:03"]
    );
    for (given, want) in [
        ("http://192.168.68.1", "http://192.168.68.1"),
        ("http://192.168.68.1/", "http://192.168.68.1"),
        (" deco.lan:80 ", "http://deco.lan:80"),
    ] {
        let mut cfg = parse(&format!("host: \"{given}\"\npassword: {SECRET}\n")).unwrap();
        validate(&mut cfg).unwrap();
        assert_eq!(cfg.host, want);
    }
}

#[test]
fn bad_hosts_are_rejected() {
    for host in [
        "https://192.168.68.1",
        "http://192.168.68.1/admin",
        "192.168.68.1/x",
        "",
    ] {
        let msg = invalid(&format!("host: \"{host}\"\npassword: {SECRET}\n"));
        assert!(msg.contains("host"), "{host}: {msg}");
    }
}

#[test]
fn ranges_are_checked_and_named() {
    for (field, bad) in [
        ("poll_interval_secs", 0),
        ("poll_interval_secs", 3601),
        ("consider_home_secs", 86401),
        ("outage_secs", 59),
        ("device_list_interval_secs", 59),
        ("request_timeout_secs", 0),
        ("request_timeout_secs", 61),
    ] {
        let msg = invalid(&base(&format!("{field}: {bad}\n")));
        assert!(msg.contains(field), "{field}={bad}: {msg}");
    }
    let mut cfg = parse(&base("consider_home_secs: 0\n")).unwrap();
    validate(&mut cfg).expect("0 is allowed for consider_home_secs");
}

#[test]
fn people_rules() {
    let msg = invalid(&base("people:\n  - name: Jim\n    macs: []\n"));
    assert!(msg.contains("people[0].macs"), "{msg}");
    let msg = invalid(&base(
        "people:\n  - name: Jim\n    macs: [aa:bb:cc:dd:ee:01]\n  - name: Stacy\n    macs: [aa:bb]\n",
    ));
    assert!(
        msg.contains("people[1].macs[0]") && msg.contains("`aa:bb` is not a MAC address"),
        "{msg}"
    );
    let msg = invalid(&base(
        "people:\n  - name: Jim\n    macs: [aa:bb:cc:dd:ee:01]\n  - name: \"jim!\"\n    macs: [aa:bb:cc:dd:ee:02]\n",
    ));
    assert!(msg.contains("people[1]") && msg.contains("jim"), "{msg}");
    let msg = invalid(&base(
        "people:\n  - name: Jim\n    macs: [aa:bb:cc:dd:ee:01]\n  - name: Stacy\n    macs: [AA-BB-CC-DD-EE-01]\n",
    ));
    assert!(
        msg.contains("people[1].macs[0]") && msg.contains("people[0]"),
        "{msg}"
    );
    let msg = invalid(&base(
        "people:\n  - name: Adult home\n    macs: [aa:bb:cc:dd:ee:01]\n",
    ));
    assert!(
        msg.contains("people[0].name") && msg.contains("adult_home"),
        "{msg}"
    );
}

#[test]
fn an_unknown_key_is_rejected_without_the_password() {
    let msg = parse(&base("pasword: oops\n")).unwrap_err().to_string();
    assert!(msg.contains("pasword"), "{msg}");
    assert!(!msg.contains(SECRET), "{msg}");
}

#[test]
fn debug_hides_the_password() {
    let cfg = parse(&base(PEOPLE)).unwrap();
    let text = format!("{cfg:?}");
    assert!(!text.contains(SECRET), "{text}");
    assert!(text.contains("<redacted>"), "{text}");
}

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

#[test]
fn the_schema_marks_the_password_and_the_tuning_fields() {
    let root = serde_json::to_value(Deco::default().config_schema()).unwrap();
    assert_eq!(flagged(&root["properties"], "writeOnly"), ["password"]);
    assert_eq!(
        flagged(&root["properties"], "x-lar-advanced"),
        [
            "device_list_interval_secs",
            "outage_secs",
            "request_timeout_secs",
            "username"
        ]
    );
    assert_eq!(Deco::default().domain(), "deco");
}
