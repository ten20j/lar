//! Integration tests for the config loader.

use std::path::{Path, PathBuf};

use lar_config::{
    Condition, ConfigErrors, DurationSpec, StepKind, Trigger, load, load_automation_file,
    load_plugin, load_plugin_text, load_script_file,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn errs(name: &str) -> ConfigErrors {
    load(&fixture(name)).expect_err("expected errors")
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn valid_loads() {
    let c = load(&fixture("valid")).unwrap();
    assert_eq!(c.lar.time_zone.as_deref(), Some("America/Los_Angeles"));
    assert_eq!(c.automations.len(), 1);
    assert_eq!(c.automations[0].id, "spike_tick");
    let p = &c.plugins["ntfy"];
    assert!(
        p.text.contains("topic: \"lar-test-topic-0000\""),
        "{}",
        p.text
    );
    assert!(p.path.ends_with("plugins/ntfy.yaml"));
}

#[test]
fn bad_yaml_reports_line() {
    let e = errs("bad_yaml");
    assert_eq!(e.0.len(), 1);
    assert!(e.0[0].path.ends_with("lar.yaml"));
    assert!(e.0[0].line.is_some(), "{e}");
}

#[test]
fn unknown_field_has_line_and_name() {
    let e = errs("unknown_field");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(2));
    assert!(e.0[0].message.contains("colour"), "{e}");
}

#[test]
fn dup_id_reported() {
    let e = errs("dup_id");
    assert!(e.0.iter().any(|x| x.message.contains("duplicate")), "{e}");
    assert!(e.0.iter().any(|x| x.path.ends_with("b.yaml")));
}

#[test]
fn id_mismatch_reported() {
    let e = errs("id_mismatch");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(1));
    assert!(e.0[0].message.contains("must equal the file name"), "{e}");
}

#[test]
fn bad_tz_reported() {
    let e = errs("bad_tz");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(1));
    assert!(e.0[0].message.contains("Mars/Olympus_Mons"));
}

#[test]
fn missing_lar_yaml_is_error_but_other_dirs_still_checked() {
    let e = errs("missing_lar_yaml");
    assert_eq!(e.0.len(), 1);
    assert!(e.0[0].path.ends_with("lar.yaml"));
    assert!(e.0[0].message.contains("not found"));
}

#[test]
fn two_errors_both_reported() {
    let e = errs("two_errors");
    assert_eq!(e.0.len(), 2, "{e}");
    assert!(e.0.iter().any(|x| x.path.ends_with("lar.yaml")));
    assert!(e.0.iter().any(|x| x.path.ends_with("broken.yaml")));
}

#[test]
fn missing_optional_dirs_are_fine() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    let c = load(d.path()).unwrap();
    assert!(c.plugins.is_empty() && c.automations.is_empty());
    assert_eq!(c.lar.api.listen.to_string(), "127.0.0.1:8124");
}

#[test]
fn other_files_ignored_and_bad_stem_rejected() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(d.path(), "plugins/notes.txt", "hi");
    write(d.path(), "plugins/Bad-Name.yaml", "a: 1\n");
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e}");
    assert!(e.0[0].message.contains("[a-z0-9_]+"));
}

#[test]
fn unknown_trigger_key_rejected_with_line() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        "id: t\ntriggers:\n  - trigger: time\n    at: \"07:00\"\n    bogus: 1\nactions:\n  - action: notify.ntfy\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e}");
    assert_eq!(e.0[0].line, Some(5));
    assert!(e.0[0].message.contains("bogus"));
}

#[test]
fn empty_triggers_and_actions_rejected() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        "id: t\ntriggers: []\nactions: []\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 2, "{e}");
}

#[test]
fn missing_secret_names_secret_file_and_line() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(d.path(), "secrets.yaml", "other: x\n");
    write(
        d.path(),
        "plugins/ntfy.yaml",
        "server: a\ntopic: !secret nope\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e}");
    assert!(e.0[0].path.ends_with("plugins/ntfy.yaml"));
    assert_eq!(e.0[0].line, Some(2));
    assert!(e.0[0].message.contains("`nope`"));
}

#[test]
fn secret_values_never_appear_in_errors() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "secrets.yaml", "addr: hunter2-not-an-address\n");
    // A bad value in lar.yaml: serde quotes the offending text in its message.
    write(d.path(), "lar.yaml", "api:\n  listen: !secret addr\n");
    write(
        d.path(),
        "automations/t.yaml",
        "id: t\ntriggers:\n  - trigger: !secret addr\n    at: \"07:00\"\nactions:\n  - action: !secret addr\n",
    );
    let e = load(d.path()).unwrap_err();
    let shown = format!("{e}\n{e:?}");
    assert!(!e.0.is_empty());
    assert!(!shown.contains("hunter2"), "leaked: {shown}");
}

#[test]
fn secret_in_unknown_tz_is_redacted() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "secrets.yaml", "tz: s3cr3t-zone\n");
    write(d.path(), "lar.yaml", "time_zone: !secret tz\n");
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1);
    assert!(!e.to_string().contains("s3cr3t"), "{e}");
}

fn script<'a>(c: &'a lar_config::Config, id: &str) -> &'a lar_config::Script {
    c.scripts.iter().find(|s| s.id == id).expect(id)
}

#[test]
fn midnight_tasks_fixture_parses_to_the_expected_model() {
    let c = load(&fixture("midnight")).unwrap();
    assert_eq!(c.automations.len(), 1);
    assert_eq!(c.scripts.len(), 2);
    let a = &c.automations[0];
    assert_eq!(a.alias.as_deref(), Some("Midnight tasks"));
    assert!(matches!(&a.triggers[0], Trigger::Time { at, weekday, .. }
        if at == &["00:00:00"] && weekday.is_empty()));
    assert!(
        matches!(&a.conditions[0], Condition::State { state, enabled: false, .. }
        if state == &["on"])
    );
    assert_eq!(a.actions.len(), 4);
    assert!(a.actions[0].continue_on_error);
    assert!(matches!(&a.actions[1].kind, StepKind::WaitTemplate {
        timeout: Some(DurationSpec::Fixed(d)), continue_on_timeout: true, .. }
        if d.as_secs() == 120));
    let StepKind::If { then, .. } = &a.actions[2].kind else {
        panic!("{:?}", a.actions[2]);
    };
    let StepKind::Call { action, data, .. } = &then[0].kind else {
        panic!("{:?}", then[0]);
    };
    assert_eq!(action, "notify.pushover");
    assert_eq!(data["priority"], 1);
    assert!(then[0].continue_on_error);

    let d = script(&c, "run_dishwasher");
    assert_eq!(d.alias.as_deref(), Some("Run dishwasher"));
    assert_eq!(d.sequence.len(), 3);
    assert!(matches!(&d.sequence[1].kind, StepKind::If { then, .. }
        if matches!(&then[0].kind, StepKind::Stop { reason, error: false }
            if reason == "Dishwasher is already running")));
    let StepKind::Repeat {
        until,
        sequence,
        count,
        ..
    } = &d.sequence[2].kind
    else {
        panic!("{:?}", d.sequence[2]);
    };
    assert!(count.is_none());
    assert_eq!(sequence.len(), 4);
    assert!(
        matches!(&until[0], Condition::Template { value_template, .. }
        if value_template.contains("repeat.index >= 3"))
    );
    let StepKind::If { then, else_, .. } = &sequence[2].kind else {
        panic!("{:?}", sequence[2]);
    };
    assert!(matches!(&then[0].kind, StepKind::Call { target, .. }
        if target == &["button.dishwasher_resume_program"]));
    assert!(matches!(&else_[0].kind, StepKind::Call { data, .. }
        if data["option"] == "dishcare_dishwasher_program_auto_2"));

    let y = script(&c, "start_dryer");
    assert_eq!(y.sequence.len(), 2);
    let StepKind::If { then, .. } = &y.sequence[1].kind else {
        panic!("{:?}", y.sequence[1]);
    };
    assert_eq!(then.len(), 3);
}

#[test]
fn ha_forms_fixture_parses() {
    let c = load(&fixture("ha_forms")).unwrap();
    let a = &c.automations[0];
    // `weekday: [..]` and `state: ["on"]` in flow style.
    assert!(matches!(&a.triggers[0], Trigger::Time { weekday, .. } if weekday.len() == 7));
    assert!(matches!(&a.conditions[0], Condition::State { state, .. } if state == &["on"]));
    let d = script(&c, "run_dishwasher");
    // The list-shaped `until: ["{{ ... }}"]`.
    let StepKind::Repeat { until, .. } = &d.sequence[3].kind else {
        panic!("{:?}", d.sequence[3]);
    };
    assert_eq!(until.len(), 1);
    assert!(
        matches!(&d.sequence[0].kind, StepKind::Call { action, target, .. }
        if action == "homeassistant.reload_config_entry"
            && target == &["sensor.dishwasher_operation_state"])
    );
    assert_eq!(script(&c, "start_dryer").sequence.len(), 1);
}

#[test]
fn scripts_get_ids_from_file_names_and_bad_names_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "scripts/Bad-Name.yaml",
        "sequence: [{delay: 1}]\n",
    );
    write(d.path(), "scripts/ok_1.yaml", "sequence: [{delay: 1}]\n");
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e}");
    assert!(e.0[0].message.contains("[a-z0-9_]+"), "{e}");
    std::fs::remove_file(d.path().join("scripts/Bad-Name.yaml")).unwrap();
    let c = load(d.path()).unwrap();
    assert_eq!(c.scripts[0].id, "ok_1");
}

#[test]
fn script_errors_are_reported_with_lines() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "scripts/a.yaml",
        "sequence:\n  - if: \"{{ x }}\"\n    then:\n      - action: nodot\n",
    );
    write(d.path(), "scripts/b.yaml", "id: b\nsequence: []\n");
    write(d.path(), "scripts/c.yaml", "sequence: []\n");
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 3, "{e}");
    let a = e.0.iter().find(|x| x.path.ends_with("a.yaml")).unwrap();
    assert_eq!(a.line, Some(4));
    assert!(a.message.contains("domain.name"));
    let b = e.0.iter().find(|x| x.path.ends_with("b.yaml")).unwrap();
    assert_eq!(b.line, Some(1));
    assert!(b.message.contains("`id`"));
    let c = e.0.iter().find(|x| x.path.ends_with("c.yaml")).unwrap();
    assert!(c.message.contains("at least one step"));
}

#[test]
fn several_problems_in_one_file_are_all_reported() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        "id: other\ntriggers:\n  - trigger: time\n    at: \"07:00\"\nactions:\n  - action: nodot\n  - action: Also.Bad\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 3, "{e}");
    assert!(e.0.iter().all(|x| x.path.ends_with("t.yaml")));
    let lines: Vec<_> = e.0.iter().map(|x| x.line).collect();
    assert!(lines.contains(&Some(1)) && lines.contains(&Some(6)) && lines.contains(&Some(7)));
}

#[test]
fn nested_actions_are_checked() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        "id: t\ntriggers: [{trigger: time, at: \"07:00\"}]\nactions:\n  - parallel:\n      - repeat:\n          count: 2\n          sequence:\n            - action: bad\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1, "{e}");
    assert_eq!(e.0[0].line, Some(8));
}

fn parse_err(yaml: &str) -> lar_config::ConfigError {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(d.path(), "automations/t.yaml", yaml);
    let mut e = load(d.path()).unwrap_err().0;
    assert_eq!(e.len(), 1, "{e:?}");
    e.remove(0)
}

#[test]
fn unknown_step_key_trigger_platform_target_and_duration_errors_have_lines() {
    let head = "id: t\ntriggers: [{trigger: time, at: \"07:00\"}]\nactions:\n";
    let e = parse_err(&format!(
        "{head}  - action: a.b\n  - action: c.d\n    colour: red\n"
    ));
    assert_eq!(e.line, Some(6));
    assert!(e.message.contains("colour"), "{e}");

    let e = parse_err("id: t\ntriggers:\n  - trigger: webhook\nactions: []\n");
    assert_eq!(e.line, Some(3));
    assert!(e.message.contains("webhook"), "{e}");

    let e = parse_err(&format!(
        "{head}  - action: a.b\n    target:\n      device_id: abc\n"
    ));
    assert_eq!(e.line, Some(6));
    assert!(
        e.message
            .contains("device and area targets aren't supported; use entity_id"),
        "{e}"
    );

    let e = parse_err(&format!("{head}  - delay: soon\n"));
    assert_eq!(e.line, Some(4));
    assert!(e.message.contains("soon"), "{e}");
}

#[test]
fn unquoted_on_is_rejected_and_quoted_on_is_accepted() {
    let head = "id: t\ntriggers: [{trigger: time, at: \"07:00\"}]\nactions:\n  - condition: state\n    entity_id: a.b\n";
    let e = parse_err(&format!("{head}    state: on\n"));
    assert_eq!(e.line, Some(6));
    assert!(e.message.contains("quote it"), "{e}");
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        &format!("{head}    state: \"on\"\n"),
    );
    assert!(load(d.path()).is_ok());
}

#[test]
fn secrets_apply_to_scripts_and_fill_redact() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(d.path(), "secrets.yaml", "word: hunter2-secret\n");
    write(
        d.path(),
        "scripts/s.yaml",
        "sequence:\n  - action: notify.x\n    data: {message: !secret word}\n",
    );
    let c = load(d.path()).unwrap();
    let StepKind::Call { data, .. } = &c.scripts[0].sequence[0].kind else {
        panic!()
    };
    assert_eq!(data["message"], "hunter2-secret");
    assert_eq!(c.redact.apply("a hunter2-secret b"), "a <secret> b");

    // A missing secret in a script names the script file and line.
    write(
        d.path(),
        "scripts/s.yaml",
        "sequence:\n  - action: notify.x\n    data: {message: !secret nope}\n",
    );
    let e = load(d.path()).unwrap_err();
    assert!(e.0[0].path.ends_with("scripts/s.yaml"));
    assert_eq!(e.0[0].line, Some(3));
    assert!(e.0[0].message.contains("`nope`"));
}

#[test]
fn secret_in_a_script_never_leaks_through_an_error() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(d.path(), "secrets.yaml", "dur: hunter2-not-a-duration\n");
    write(
        d.path(),
        "scripts/s.yaml",
        "sequence:\n  - delay: !secret dur\n",
    );
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1);
    let shown = format!("{e}\n{e:?}");
    assert!(!shown.contains("hunter2"), "leaked: {shown}");
}

#[test]
fn single_file_loaders() {
    let d = tempfile::tempdir().unwrap();
    write(
        d.path(),
        "t.yaml",
        "id: t\ntriggers: [{trigger: time, at: \"07:00\"}]\nactions: [{action: a.b}]\n",
    );
    assert_eq!(
        load_automation_file(&d.path().join("t.yaml")).unwrap().id,
        "t"
    );
    write(
        d.path(),
        "other.yaml",
        "id: t\ntriggers: []\nactions: [{action: a.b}]\n",
    );
    let e = load_automation_file(&d.path().join("other.yaml")).unwrap_err();
    assert!(e.to_string().contains("must equal the file name"), "{e}");
    let e = load_automation_file(&d.path().join("missing.yaml")).unwrap_err();
    assert!(e.to_string().contains("not found"), "{e}");

    write(d.path(), "s.yaml", "sequence: [{delay: 1}]\n");
    assert_eq!(load_script_file(&d.path().join("s.yaml")).unwrap().id, "s");
    write(d.path(), "bad.yaml", "sequence: [{bogus: 1}]\n");
    let e = load_script_file(&d.path().join("bad.yaml")).unwrap_err();
    assert_eq!(e.0[0].line, Some(1));
}

#[test]
fn plugin_loaders_apply_secrets_and_validate_text() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "secrets.yaml", "topic: abc-topic\n");
    write(d.path(), "plugins/ntfy.yaml", "topic: !secret topic\n");
    let p = load_plugin(d.path(), "ntfy").unwrap();
    assert!(p.text.contains("topic: \"abc-topic\""), "{}", p.text);
    assert_eq!(p.redact, vec!["abc-topic".to_string()]);
    assert!(p.path.ends_with("plugins/ntfy.yaml"));

    let e = load_plugin(d.path(), "nothere").unwrap_err();
    assert!(e.to_string().contains("not found"), "{e}");
    let e = load_plugin(d.path(), "Bad").unwrap_err();
    assert!(e.to_string().contains("[a-z0-9_]+"), "{e}");

    // Unsaved text: secrets resolve, syntax errors carry a line, the file on disk is untouched.
    let p = load_plugin_text(d.path(), "ntfy", "x: !secret topic\n").unwrap();
    assert!(p.text.contains("abc-topic"));
    let e = load_plugin_text(d.path(), "ntfy", "a: 1\nb: [unclosed\n").unwrap_err();
    assert!(e.0[0].line.is_some(), "{e}");
    let e = load_plugin_text(d.path(), "ntfy", "x: !secret missing\n").unwrap_err();
    assert_eq!(e.0[0].line, Some(1));
    assert!(e.0[0].message.contains("`missing`"));
    assert!(load_plugin_text(d.path(), "brand_new", "").is_ok());
}

/// Parses one automation with the given trigger lines; returns the error or the first trigger.
fn start_trigger(trigger_yaml: &str) -> Result<Trigger, lar_config::ConfigError> {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    write(
        d.path(),
        "automations/t.yaml",
        &format!("id: t\ntriggers:\n  - {trigger_yaml}\nactions:\n  - action: notify.ntfy\n"),
    );
    match load(d.path()) {
        Ok(c) => Ok(c.automations[0].triggers[0].clone()),
        Err(mut e) => {
            assert_eq!(e.0.len(), 1, "{e}");
            Err(e.0.remove(0))
        }
    }
}

#[test]
fn start_trigger_parses_in_both_spellings() {
    for kind in ["homeassistant", "lar"] {
        let t = start_trigger(&format!("trigger: {kind}\n    event: start")).unwrap();
        assert!(matches!(t, Trigger::Start { .. }), "{t:?}");
    }
    // The old `platform:` key works too, and `id` and `enabled` are kept.
    let t =
        start_trigger("platform: lar\n    event: start\n    id: boot\n    enabled: false").unwrap();
    let Trigger::Start { common } = t else {
        panic!("{t:?}");
    };
    assert_eq!(common.id.as_deref(), Some("boot"));
    assert!(!common.enabled);
}

#[test]
fn start_trigger_rejects_shutdown_missing_event_and_unknown_keys() {
    let e = start_trigger("trigger: homeassistant\n    event: shutdown").unwrap_err();
    assert!(e.message.contains("event"), "{e:?}");
    assert!(e.message.contains("only `start`"), "{e:?}");
    assert_eq!(e.line, Some(3));

    let e = start_trigger("trigger: lar\n    event: bogus").unwrap_err();
    assert!(e.message.contains("event"), "{e:?}");

    let e = start_trigger("trigger: homeassistant").unwrap_err();
    assert!(e.message.contains("event"), "{e:?}");

    let e = start_trigger("trigger: lar\n    event: start\n    offset: 5").unwrap_err();
    assert!(e.message.contains("offset"), "{e:?}");

    // A start event is not a sun event.
    let e = start_trigger("trigger: sun\n    event: start").unwrap_err();
    assert!(e.message.contains("event"), "{e:?}");
}
