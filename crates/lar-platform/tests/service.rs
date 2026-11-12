//! Service file text, install/uninstall command sequences, and status parsing.
//! Nothing here touches the real launchctl or systemctl.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lar_platform::service::{
    install_launchd, install_systemd, status_launchd, status_systemd, uninstall_launchd,
    uninstall_systemd,
};
use lar_platform::{PlatformError, Runner, ServiceSpec, launchd_plist, systemd_unit};

/// Records every command and answers from a script: the first rule whose text is contained in the
/// command line wins; anything else succeeds with no output.
struct FakeRunner {
    calls: Mutex<Vec<String>>,
    rules: Vec<(&'static str, i32, String)>,
}

impl FakeRunner {
    fn new(rules: Vec<(&'static str, i32, String)>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            rules,
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Runner for FakeRunner {
    fn run(&self, program: &str, args: &[&str]) -> io::Result<(i32, String)> {
        let line = format!("{program} {}", args.join(" "));
        self.calls.lock().unwrap().push(line.clone());
        for (needle, code, out) in &self.rules {
            if line.contains(needle) {
                return Ok((*code, out.clone()));
            }
        }
        Ok((0, String::new()))
    }
}

fn uid_runner() -> FakeRunner {
    FakeRunner::new(vec![("id -u", 0, "501\n".into())])
}

/// A fresh empty directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lar-platform-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A spec whose `exe` is a real (fake) binary under `home`, so the app bundle can copy it.
fn plain_spec(home: &Path) -> ServiceSpec {
    let exe = home.join("bin/lar");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"fake lar binary").unwrap();
    ServiceSpec {
        exe,
        config_dir: home.join("lar-config"),
        log_file: home.join("Library/Logs/Lar/lar.log"),
    }
}

fn awkward_spec() -> ServiceSpec {
    ServiceSpec {
        exe: "/Applications/Lar & Co/lar".into(),
        config_dir: "/Users/jim he/My <Config>".into(),
        log_file: "/Users/jim he/Logs/lar.log".into(),
    }
}

#[test]
fn plist_golden_with_spaces_and_ampersand() {
    let expected = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>dev.lar.hub</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Applications/Lar &amp; Co/lar</string>
		<string>serve</string>
		<string>--config</string>
		<string>/Users/jim he/My &lt;Config&gt;</string>
		<string>--log-file</string>
		<string>/Users/jim he/Logs/lar.log</string>
	</array>
	<key>AssociatedBundleIdentifiers</key>
	<array>
		<string>dev.lar.hub</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>10</integer>
	<key>ProcessType</key>
	<string>Standard</string>
	<key>StandardOutPath</key>
	<string>/Users/jim he/Logs/lar.stdio.log</string>
	<key>StandardErrorPath</key>
	<string>/Users/jim he/Logs/lar.stdio.log</string>
	<key>EnvironmentVariables</key>
	<dict>
		<key>LAR_LOG</key>
		<string>info</string>
	</dict>
</dict>
</plist>
"#;
    assert_eq!(launchd_plist(&awkward_spec()), expected);
}

#[test]
fn systemd_unit_golden_quotes_paths() {
    let expected = "[Unit]\nDescription=Lar home automation hub\n\n\
        [Service]\n\
        ExecStart=\"/Applications/Lar & Co/lar\" \"serve\" \"--config\" \"/Users/jim he/My <Config>\" \"--log-file\" \"/Users/jim he/Logs/lar.log\"\n\
        Restart=on-failure\nRestartSec=10\nEnvironment=LAR_LOG=info\n\n\
        [Install]\nWantedBy=default.target\n";
    assert_eq!(systemd_unit(&awkward_spec()), expected);
}

#[test]
fn systemd_unit_escapes_percent_and_quotes() {
    let spec = ServiceSpec {
        exe: "/opt/100%/lar".into(),
        config_dir: "/c\"q".into(),
        log_file: "/l".into(),
    };
    let unit = systemd_unit(&spec);
    assert!(unit.contains("\"/opt/100%%/lar\""), "{unit}");
    assert!(unit.contains("\"/c\\\"q\""), "{unit}");
}

#[test]
fn install_launchd_writes_plist_and_runs_bootout_then_bootstrap() {
    let home = TempDir::new("inst-mac");
    let spec = plain_spec(home.path());
    let runner = uid_runner();

    let path = install_launchd(&spec, home.path(), &runner).unwrap();

    assert_eq!(
        path,
        home.path().join("Library/LaunchAgents/dev.lar.hub.plist")
    );
    let app = home.path().join("Applications/Lar.app");
    let bundled = app.join("Contents/MacOS/lar");
    assert_eq!(std::fs::read(&bundled).unwrap(), b"fake lar binary");
    assert_eq!(
        std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap(),
        lar_platform::service::app_info_plist()
    );
    let bundled_spec = ServiceSpec {
        exe: bundled,
        ..spec.clone()
    };
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        launchd_plist(&bundled_spec)
    );
    assert!(home.path().join("Library/Logs/Lar").is_dir());
    let calls = runner.calls();
    assert!(
        calls.contains(&format!("codesign --force --sign - {}", app.display())),
        "{calls:?}"
    );
    let boot: Vec<&String> = calls
        .iter()
        .filter(|c| c.starts_with("launchctl"))
        .collect();
    assert_eq!(boot[0], "launchctl bootout gui/501/dev.lar.hub");
    assert_eq!(
        *boot[1],
        format!("launchctl bootstrap gui/501 {}", path.display())
    );
    assert_eq!(boot.len(), 2);
}

#[test]
fn install_launchd_ignores_bootout_failure_but_reports_bootstrap_failure() {
    let home = TempDir::new("inst-mac-fail");
    let spec = plain_spec(home.path());
    let runner = FakeRunner::new(vec![
        ("id -u", 0, "501\n".into()),
        ("bootout", 3, "No such process".into()),
        (
            "bootstrap",
            5,
            "Bootstrap failed: 5: Input/output error\n".into(),
        ),
    ]);

    let err = install_launchd(&spec, home.path(), &runner).unwrap_err();

    match err {
        PlatformError::Command {
            command,
            code,
            output,
        } => {
            assert_eq!(command, "launchctl bootstrap");
            assert_eq!(code, 5);
            assert_eq!(output, "Bootstrap failed: 5: Input/output error");
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn uninstall_launchd_boots_out_and_deletes_the_file() {
    let home = TempDir::new("uninst-mac");
    let spec = plain_spec(home.path());
    let path = install_launchd(&spec, home.path(), &uid_runner()).unwrap();
    assert!(path.exists());

    let runner = uid_runner();
    uninstall_launchd(home.path(), &runner).unwrap();

    assert!(!path.exists());
    assert!(!home.path().join("Applications/Lar.app").exists());
    assert!(
        runner
            .calls()
            .contains(&"launchctl bootout gui/501/dev.lar.hub".to_string())
    );
    // Uninstalling again, with nothing loaded and no file, still succeeds.
    let runner = FakeRunner::new(vec![
        ("id -u", 0, "501\n".into()),
        ("bootout", 113, "Could not find service".into()),
    ]);
    uninstall_launchd(home.path(), &runner).unwrap();
}

#[test]
fn install_and_uninstall_systemd_run_the_expected_commands() {
    let home = TempDir::new("systemd");
    let spec = plain_spec(home.path());
    let runner = FakeRunner::new(vec![]);

    let path = install_systemd(&spec, home.path(), &runner).unwrap();

    assert_eq!(path, home.path().join(".config/systemd/user/lar.service"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), systemd_unit(&spec));
    assert_eq!(
        runner.calls(),
        vec![
            "systemctl --user daemon-reload",
            "systemctl --user enable --now lar"
        ]
    );

    let runner = FakeRunner::new(vec![]);
    uninstall_systemd(home.path(), &runner).unwrap();
    assert!(!path.exists());
    assert_eq!(
        runner.calls(),
        vec![
            "systemctl --user disable --now lar",
            "systemctl --user daemon-reload"
        ]
    );
}

#[test]
fn install_systemd_reports_enable_failure() {
    let home = TempDir::new("systemd-fail");
    let runner = FakeRunner::new(vec![("enable", 1, "Failed to connect to bus".into())]);
    let err = install_systemd(&plain_spec(home.path()), home.path(), &runner).unwrap_err();
    assert!(
        matches!(err, PlatformError::Command { code: 1, .. }),
        "{err:?}"
    );
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn status_launchd_running_from_captured_output() {
    let runner = FakeRunner::new(vec![
        ("id -u", 0, "501\n".into()),
        ("launchctl print", 0, fixture("launchctl-print-running.txt")),
    ]);
    assert_eq!(status_launchd(&runner).unwrap(), "running (pid 672)");
    assert!(
        runner
            .calls()
            .contains(&"launchctl print gui/501/dev.lar.hub".to_string())
    );
}

#[test]
fn status_launchd_stopped_from_captured_output() {
    let runner = FakeRunner::new(vec![
        ("id -u", 0, "501\n".into()),
        ("launchctl print", 0, fixture("launchctl-print-stopped.txt")),
    ]);
    assert_eq!(status_launchd(&runner).unwrap(), "stopped");
}

#[test]
fn status_launchd_not_installed_when_print_fails() {
    let runner = FakeRunner::new(vec![
        ("id -u", 0, "501\n".into()),
        (
            "launchctl print",
            113,
            "Could not find service \"dev.lar.hub\" in domain for user gui: 501\n".into(),
        ),
    ]);
    assert_eq!(status_launchd(&runner).unwrap(), "not installed");
}

#[test]
fn status_systemd_parses_the_three_states() {
    let running = "● lar.service - Lar home automation hub\n     Loaded: loaded (/home/j/.config/systemd/user/lar.service; enabled)\n     Active: active (running) since Sun 2026-11-08\n   Main PID: 4242 (lar)\n";
    let runner = FakeRunner::new(vec![("status", 0, running.into())]);
    assert_eq!(status_systemd(&runner).unwrap(), "running (pid 4242)");

    let stopped = "○ lar.service - Lar home automation hub\n     Loaded: loaded (/home/j/.config/systemd/user/lar.service; enabled)\n     Active: inactive (dead)\n";
    let runner = FakeRunner::new(vec![("status", 3, stopped.into())]);
    assert_eq!(status_systemd(&runner).unwrap(), "stopped");

    let missing = "Unit lar.service could not be found.\n";
    let runner = FakeRunner::new(vec![("status", 4, missing.into())]);
    assert_eq!(status_systemd(&runner).unwrap(), "not installed");
}
