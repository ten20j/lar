//! The config: parsing, defaults, validation, and the entity ids (card F0).

use std::path::PathBuf;

use lar_plugin_api::{Integration, PluginConfig};
use lar_plugin_zwave::{NodeConfig, Role, Security, Zwave, ZwaveConfig, entities_for, validate};
use lar_zwave::security::SecurityClass;

const K1: &str = "00112233445566778899aabbccddeeff";
const K2: &str = "ffeeddccbbaa99887766554433221100";
const K3: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

fn parse(text: &str) -> Result<ZwaveConfig, lar_plugin_api::PluginError> {
    PluginConfig {
        path: PathBuf::from("plugins/zwave.yaml"),
        text: text.to_string(),
        redact: vec![K1.into(), K2.into(), K3.into()],
    }
    .parse::<ZwaveConfig>()
}

const FULL: &str = "port: /dev/cu.usbserial-5A490391011
keys:
  s2_access_control: 00112233445566778899aabbccddeeff
  s2_authenticated: ffeeddccbbaa99887766554433221100
  s2_unauthenticated: 0f1e2d3c4b5a69788796a5b4c3d2e1f0
quiet_after_hours: 30
outage_secs: 90
nodes:
  - {id: 9, name: Front door, kind: contact, security: s2_authenticated}
  - {id: 14, name: Kitchen sink, kind: leak, security: s2_authenticated, quiet_after_hours: 49}
";

fn with_nodes(nodes: &str) -> String {
    format!("port: /dev/x\nnodes:\n{nodes}")
}

/// The error text of a config that parses but does not validate.
fn invalid(text: &str) -> String {
    let cfg = parse(text).unwrap();
    let msg = validate(&cfg).unwrap_err();
    for key in [K1, K2, K3] {
        assert!(!msg.contains(key), "key leaked: {msg}");
    }
    msg
}

#[test]
fn a_full_example_parses_and_validates() {
    let cfg = parse(FULL).unwrap();
    assert_eq!(cfg.nodes.len(), 2);
    assert_eq!(cfg.nodes[1].quiet_after_hours, Some(49.0));
    assert_eq!(cfg.nodes[0].security, Some(Security::S2Authenticated));
    assert_eq!(cfg.quiet_after_hours, 30.0);
    assert_eq!(cfg.outage_secs, 90);
    let ctl = validate(&cfg).unwrap();
    assert_eq!(ctl.port, PathBuf::from("/dev/cu.usbserial-5A490391011"));
    assert_eq!(ctl.security.get(&9), Some(&SecurityClass::S2Authenticated));
    assert_eq!(ctl.security.len(), 2);
    assert!(ctl.keys.s2_access_control.is_some());
    assert_eq!(ctl.keys.s2_unauthenticated.unwrap().to_hex(), K3);
}

#[test]
fn defaults_are_25_hours_and_120_seconds() {
    let cfg = parse("port: /dev/x\n").unwrap();
    assert_eq!(cfg.quiet_after_hours, 25.0);
    assert_eq!(cfg.outage_secs, 120);
    assert!(cfg.nodes.is_empty());
    let ctl = validate(&cfg).unwrap();
    assert_eq!(ctl.keys, Default::default());
}

#[test]
fn node_ids_must_be_2_to_232_and_unique() {
    for bad in [0, 1, 233] {
        let msg = invalid(&with_nodes(&format!(
            "  - {{id: {bad}, name: A, kind: contact}}\n"
        )));
        assert!(
            msg.contains("nodes[0].id") && msg.contains(&bad.to_string()),
            "{msg}"
        );
    }
    let msg = invalid(&with_nodes(
        "  - {id: 5, name: A, kind: contact}\n  - {id: 5, name: B, kind: contact}\n",
    ));
    assert!(
        msg.contains("nodes[1].id") && msg.contains("nodes[0]"),
        "{msg}"
    );
    validate(
        &parse(&with_nodes(
            "  - {id: 2, name: A, kind: leak}\n  - {id: 232, name: B, kind: contact}\n",
        ))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn names_must_be_non_empty_with_unique_slugs() {
    let msg = invalid(&with_nodes("  - {id: 5, name: \"  \", kind: contact}\n"));
    assert!(msg.contains("nodes[0].name"), "{msg}");
    let msg = invalid(&with_nodes(
        "  - {id: 5, name: Back Door, kind: contact}\n  - {id: 6, name: back-door, kind: contact}\n",
    ));
    assert!(
        msg.contains("nodes[1].name") && msg.contains("back_door"),
        "{msg}"
    );
}

#[test]
fn keys_must_be_32_hex_digits() {
    for bad in [&K1[..31], &format!("{K1}0"), &K1.replace('0', "z")] {
        let msg = invalid(&format!("port: /dev/x\nkeys:\n  s2_authenticated: {bad}\n"));
        assert!(msg.contains("keys.s2_authenticated"), "{msg}");
        assert!(!msg.contains(bad), "key text leaked: {msg}");
    }
}

#[test]
fn hours_and_seconds_must_be_positive() {
    for bad in ["0", "-1", "-0.5"] {
        let msg = invalid(&format!("port: /dev/x\nquiet_after_hours: {bad}\n"));
        assert!(msg.contains("quiet_after_hours"), "{msg}");
        let msg = invalid(&with_nodes(&format!(
            "  - {{id: 5, name: A, kind: contact, quiet_after_hours: {bad}}}\n"
        )));
        assert!(msg.contains("nodes[0].quiet_after_hours"), "{msg}");
    }
    let msg = invalid("port: /dev/x\noutage_secs: 0\n");
    assert!(msg.contains("outage_secs"), "{msg}");
}

#[test]
fn a_wrong_kind_or_an_unknown_field_is_refused_by_the_parser() {
    let err = parse(&with_nodes("  - {id: 5, name: A, kind: door}\n")).unwrap_err();
    assert!(err.to_string().contains("door"), "{err}");
    let err = parse("port: /dev/x\nbaud: 9600\n").unwrap_err();
    assert!(err.to_string().contains("baud"), "{err}");
    let err = parse(&with_nodes(
        "  - {id: 5, name: A, kind: leak, colour: red}\n",
    ))
    .unwrap_err();
    assert!(err.to_string().contains("colour"), "{err}");
}

#[test]
fn debug_shows_no_key_text() {
    let cfg = parse(FULL).unwrap();
    let text = format!("{cfg:?}");
    for key in [K1, K2, K3] {
        assert!(!text.contains(key), "{text}");
    }
    assert!(text.contains("redacted"), "{text}");
}

fn node(name: &str, kind: &str) -> NodeConfig {
    let text = format!("port: /dev/x\nnodes:\n  - {{id: 5, name: {name}, kind: {kind}}}\n");
    parse(&text).unwrap().nodes.remove(0)
}

#[test]
fn a_contact_has_three_entities() {
    let ids: Vec<_> = entities_for(&node("Front door", "contact"))
        .into_iter()
        .map(|(id, role)| (id.to_string(), role))
        .collect();
    assert_eq!(
        ids,
        [
            ("binary_sensor.front_door".to_string(), Role::Door),
            ("binary_sensor.front_door_tamper".to_string(), Role::Tamper),
            ("sensor.front_door_battery".to_string(), Role::Battery),
        ]
    );
}

#[test]
fn a_leak_sensor_has_four_entities() {
    let ids: Vec<_> = entities_for(&node("Kitchen sink", "leak"))
        .into_iter()
        .map(|(id, role)| (id.to_string(), role))
        .collect();
    assert_eq!(
        ids,
        [
            ("binary_sensor.kitchen_sink_leak".to_string(), Role::Leak),
            (
                "binary_sensor.kitchen_sink_freeze".to_string(),
                Role::Freeze
            ),
            (
                "binary_sensor.kitchen_sink_tamper".to_string(),
                Role::Tamper
            ),
            ("sensor.kitchen_sink_battery".to_string(), Role::Battery),
        ]
    );
}

#[test]
fn the_plugin_has_its_domain_and_a_schema() {
    let plugin = Zwave::default();
    assert_eq!(plugin.domain(), "zwave");
    let schema = serde_json::to_string(&plugin.config_schema()).unwrap();
    assert!(schema.contains("quiet_after_hours") && schema.contains("s2_authenticated"));
    assert_eq!(lar_plugin_zwave::ACTIONS, ["nodes"]);
}
