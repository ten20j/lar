//! The command line's shape (card F0).

use std::process::Command;

fn run(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_zwave-cli"))
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?} failed: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn help_lists_the_six_subcommands() {
    let help = run(&["--help"]);
    for name in ["info", "backup", "keys", "watch", "exclude", "include"] {
        assert!(
            help.lines().any(|l| l.trim_start().starts_with(name)),
            "`{name}` missing from:\n{help}"
        );
    }
}

#[test]
fn include_help_shows_its_options() {
    let help = run(&["include", "--help"]);
    for flag in ["--secrets", "--no-pin", "--wait", "--port"] {
        assert!(help.contains(flag), "{flag} missing from:\n{help}");
    }
}
