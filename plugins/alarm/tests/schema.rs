//! The alarm config and `setup` (card F0).

use std::path::PathBuf;

use lar_plugin_alarm::{Alarm, AlarmConfig, ENTITY_ACTIONS, Mode, OpenPolicy};
use lar_plugin_api::testing::fake_ctx;
use lar_plugin_api::{ActionKind, EntityId, Integration, PluginConfig, PluginError};

const JIM: &str = "
name: Security
modes:
  away: {exit_delay_secs: 60, entry_delay_secs: 60}
  home: {}
trigger_mins: 30
open_sensors: bypass
sensors:
  - {entity: binary_sensor.front_door, tamper: binary_sensor.front_door_tamper}
  - {entity: binary_sensor.garage_side_door, tamper: binary_sensor.garage_side_door_tamper}
  - {entity: binary_sensor.garage_front_door, tamper: binary_sensor.garage_front_door_tamper}
  - {entity: binary_sensor.master_sliding_door, tamper: binary_sensor.master_sliding_door_tamper}
  - {entity: binary_sensor.family_sliding_door, tamper: binary_sensor.family_sliding_door_tamper}
";

const MINIMAL: &str = "
modes: {home: {}}
sensors:
  - entity: binary_sensor.door
";

fn plugin_config(text: &str) -> PluginConfig {
    PluginConfig {
        path: PathBuf::from("alarm.yaml"),
        text: text.to_string(),
        redact: vec![],
    }
}

fn parse(text: &str) -> Result<AlarmConfig, PluginError> {
    plugin_config(text).parse::<AlarmConfig>()
}

fn eid(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

/// A valid config to break one field at a time.
fn ok() -> AlarmConfig {
    parse(MINIMAL).unwrap()
}

fn invalid(cfg: &AlarmConfig, field: &str) {
    let err = cfg.validate().unwrap_err();
    assert!(err.starts_with(field), "{err:?} should start with {field}");
}

#[test]
fn the_example_parses_and_validates() {
    let cfg = parse(JIM).unwrap();
    cfg.validate().unwrap();
    assert_eq!(cfg.sensors.len(), 5);
    assert_eq!(cfg.modes[&Mode::Away].exit_delay_secs, 60);
    assert_eq!(cfg.modes[&Mode::Away].entry_delay_secs, 60);
    assert_eq!(cfg.modes[&Mode::Home].exit_delay_secs, 0);
    assert!(!cfg.modes.contains_key(&Mode::Night));
    assert_eq!(
        cfg.sensors[0].tamper,
        Some(eid("binary_sensor.front_door_tamper"))
    );
}

#[test]
fn defaults() {
    let cfg = ok();
    cfg.validate().unwrap();
    assert_eq!(cfg.name, "Security");
    assert_eq!(cfg.trigger_mins, 30);
    assert_eq!(cfg.open_sensors, OpenPolicy::Bypass);
    assert_eq!(cfg.modes[&Mode::Home].exit_delay_secs, 0);
    assert_eq!(cfg.modes[&Mode::Home].entry_delay_secs, 0);
    assert!(!cfg.sensors[0].instant);
    assert!(cfg.sensors[0].modes.is_empty());
    assert!(cfg.sensors[0].tamper.is_none());
}

#[test]
fn entity_ids_follow_the_name() {
    let cfg = ok();
    assert_eq!(cfg.entity_id().as_str(), "alarm_control_panel.security");
    assert_eq!(cfg.switch_id().as_str(), "switch.security_auto_arm");
    let mut cfg = ok();
    cfg.name = "Back House!".to_string();
    assert_eq!(cfg.entity_id().as_str(), "alarm_control_panel.back_house");
    assert_eq!(cfg.switch_id().as_str(), "switch.back_house_auto_arm");
}

#[test]
fn validate_rejects_each_bad_field_and_names_it() {
    let mut c = ok();
    c.modes.clear();
    invalid(&c, "modes");

    let mut c = ok();
    c.sensors.clear();
    invalid(&c, "sensors");

    let mut c = ok();
    let first = c.sensors[0].clone();
    c.sensors = (0..65)
        .map(|i| {
            let mut s = first.clone();
            s.entity = eid(&format!("binary_sensor.door_{i}"));
            s
        })
        .collect();
    invalid(&c, "sensors");
    c.sensors.pop();
    c.validate().unwrap();

    let mut c = ok();
    c.sensors.push(c.sensors[0].clone());
    invalid(&c, "sensors[1].entity");

    let mut c = ok();
    c.sensors[0].entity = eid("sensor.door");
    invalid(&c, "sensors[0].entity");

    let mut c = ok();
    c.sensors[0].tamper = Some(eid("switch.tamper"));
    invalid(&c, "sensors[0].tamper");

    let mut c = ok();
    c.sensors[0].modes = vec![Mode::Night];
    invalid(&c, "sensors[0].modes");

    let mut c = ok();
    c.modes.get_mut(&Mode::Home).unwrap().exit_delay_secs = 601;
    invalid(&c, "modes.home.exit_delay_secs");

    let mut c = ok();
    c.modes.get_mut(&Mode::Home).unwrap().entry_delay_secs = 601;
    invalid(&c, "modes.home.entry_delay_secs");
    c.modes.get_mut(&Mode::Home).unwrap().entry_delay_secs = 600;
    c.validate().unwrap();

    for bad in [0, 121] {
        let mut c = ok();
        c.trigger_mins = bad;
        invalid(&c, "trigger_mins");
    }
    for good in [1, 120] {
        let mut c = ok();
        c.trigger_mins = good;
        c.validate().unwrap();
    }

    let mut c = ok();
    c.name = String::new();
    invalid(&c, "name");
    c.name = "x".repeat(65);
    invalid(&c, "name");
    c.name = "x".repeat(64);
    c.validate().unwrap();
}

#[test]
fn an_unknown_field_is_a_parse_error_naming_it() {
    for text in [
        format!("{MINIMAL}\nvolume: 11\n"),
        "modes: {home: {speed: 1}}\nsensors: [{entity: binary_sensor.door}]\n".to_string(),
        "modes: {home: {}}\nsensors: [{entity: binary_sensor.door, loud: true}]\n".to_string(),
    ] {
        let err = parse(&text).unwrap_err();
        let msg = err.to_string();
        assert!(matches!(err, PluginError::Config(_)));
        assert!(
            msg.contains("volume") || msg.contains("speed") || msg.contains("loud"),
            "{msg}"
        );
    }
}

#[test]
fn watches_follows_the_sensor_modes() {
    let mut cfg = parse(JIM).unwrap();
    let front = eid("binary_sensor.front_door");
    let side = eid("binary_sensor.garage_side_door");
    // An empty list means every configured mode, and only the configured ones.
    assert!(cfg.watches(&front, Mode::Home));
    assert!(cfg.watches(&front, Mode::Away));
    assert!(!cfg.watches(&front, Mode::Night));
    // A list narrows it.
    cfg.sensors[1].modes = vec![Mode::Away];
    assert!(!cfg.watches(&side, Mode::Home));
    assert!(cfg.watches(&side, Mode::Away));
    // A sensor that isn't configured is never watched.
    assert!(!cfg.watches(&eid("binary_sensor.window"), Mode::Away));
}

#[test]
fn the_schema_is_an_object_with_the_config_fields() {
    let schema = serde_json::to_value(Alarm::default().config_schema()).unwrap();
    let props = schema["properties"].as_object().unwrap();
    for key in ["name", "modes", "sensors", "trigger_mins", "open_sensors"] {
        assert!(props.contains_key(key), "missing {key}");
    }
}

#[tokio::test]
async fn setup_declares_two_entities_and_seven_actions() {
    let (ctx, _backend, _cancel) = fake_ctx("alarm");
    let mut alarm = Alarm::default();
    assert_eq!(alarm.domain(), "alarm");
    let setup = alarm.setup(&ctx, &plugin_config(JIM)).await.unwrap();

    let ids: Vec<&str> = setup.entities.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        ids,
        ["alarm_control_panel.security", "switch.security_auto_arm"]
    );
    assert_eq!(setup.entities[0].name.as_deref(), Some("Security"));
    assert_eq!(setup.entities[1].name.as_deref(), Some("Security auto-arm"));

    assert_eq!(setup.actions.len(), 7);
    assert_eq!(ENTITY_ACTIONS.len(), 7);
    assert!(setup.actions.iter().all(|a| a.kind == ActionKind::Entity));
    for (domain, name) in ENTITY_ACTIONS {
        assert!(
            setup
                .actions
                .iter()
                .any(|a| a.domain == *domain && a.name == *name),
            "missing {domain}.{name}"
        );
    }
}

#[tokio::test]
async fn setup_rejects_an_invalid_config_with_a_config_error() {
    let (ctx, _backend, _cancel) = fake_ctx("alarm");
    let mut alarm = Alarm::default();
    let text = "modes: {home: {}}\nsensors: [{entity: sensor.door}]\n";
    let err = alarm.setup(&ctx, &plugin_config(text)).await.unwrap_err();
    assert!(
        matches!(&err, PluginError::Config(m) if m.contains("sensors[0].entity")),
        "{err}"
    );
}
