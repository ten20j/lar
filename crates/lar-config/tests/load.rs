//! Integration tests for the config loader.

use std::path::{Path, PathBuf};

use lar_config::{ConfigErrors, load};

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
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
fn bad_yaml_reports_line() {
    let e = errs("bad_yaml");
    assert_eq!(e.0.len(), 1);
    assert!(e.0[0].path.ends_with("lar.yaml"));
    assert!(e.0[0].line.is_some(), "{e}");
}

#[test]
#[ignore = "until card C1"]
fn unknown_field_has_line_and_name() {
    let e = errs("unknown_field");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(2));
    assert!(e.0[0].message.contains("colour"), "{e}");
}

#[test]
#[ignore = "until card C1"]
fn dup_id_reported() {
    let e = errs("dup_id");
    assert!(e.0.iter().any(|x| x.message.contains("duplicate")), "{e}");
    assert!(e.0.iter().any(|x| x.path.ends_with("b.yaml")));
}

#[test]
#[ignore = "until card C1"]
fn id_mismatch_reported() {
    let e = errs("id_mismatch");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(1));
    assert!(e.0[0].message.contains("must equal the file name"), "{e}");
}

#[test]
#[ignore = "until card C1"]
fn bad_tz_reported() {
    let e = errs("bad_tz");
    assert_eq!(e.0.len(), 1);
    assert_eq!(e.0[0].line, Some(1));
    assert!(e.0[0].message.contains("Mars/Olympus_Mons"));
}

#[test]
#[ignore = "until card C1"]
fn missing_lar_yaml_is_error_but_other_dirs_still_checked() {
    let e = errs("missing_lar_yaml");
    assert_eq!(e.0.len(), 1);
    assert!(e.0[0].path.ends_with("lar.yaml"));
    assert!(e.0[0].message.contains("not found"));
}

#[test]
#[ignore = "until card C1"]
fn two_errors_both_reported() {
    let e = errs("two_errors");
    assert_eq!(e.0.len(), 2, "{e}");
    assert!(e.0.iter().any(|x| x.path.ends_with("lar.yaml")));
    assert!(e.0.iter().any(|x| x.path.ends_with("broken.yaml")));
}

#[test]
#[ignore = "until card C1"]
fn missing_optional_dirs_are_fine() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "lar.yaml", "{}\n");
    let c = load(d.path()).unwrap();
    assert!(c.plugins.is_empty() && c.automations.is_empty());
    assert_eq!(c.lar.api.listen.to_string(), "127.0.0.1:8124");
}

#[test]
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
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
#[ignore = "until card C1"]
fn secret_in_unknown_tz_is_redacted() {
    let d = tempfile::tempdir().unwrap();
    write(d.path(), "secrets.yaml", "tz: s3cr3t-zone\n");
    write(d.path(), "lar.yaml", "time_zone: !secret tz\n");
    let e = load(d.path()).unwrap_err();
    assert_eq!(e.0.len(), 1);
    assert!(!e.to_string().contains("s3cr3t"), "{e}");
}
