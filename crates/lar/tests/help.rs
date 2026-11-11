//! `lar --help` lists every command of the Phase 1 plan section 5.10 (F0b).

use std::process::Command;

fn help(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(args)
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn help_lists_every_command() {
    let text = help(&[]);
    for cmd in [
        "serve", "check", "run", "call", "states", "presence", "import", "status", "password",
        "service",
    ] {
        assert!(
            text.lines().any(|l| l.trim_start().starts_with(cmd)),
            "`{cmd}` missing from:\n{text}"
        );
    }
}

#[test]
fn flags_match_the_plan() {
    let serve = help(&["serve"]);
    for flag in ["--config", "--exit-when-ready", "--log-file"] {
        assert!(serve.contains(flag), "{flag} missing from:\n{serve}");
    }
    let call = help(&["call"]);
    for flag in ["--target", "--data", "--config"] {
        assert!(call.contains(flag), "{flag} missing from:\n{call}");
    }
    let service = help(&["service"]);
    for sub in ["install", "uninstall", "status"] {
        assert!(service.contains(sub), "{sub} missing from:\n{service}");
    }
}
