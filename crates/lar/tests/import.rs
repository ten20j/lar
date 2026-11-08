//! `lar import dyson`, run as the real binary against a temporary config directory (card IC).

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const ENTRIES: &str = r#"{
  "version": 1,
  "key": "core.config_entries",
  "data": {"entries": [
    {"domain": "dyson_local", "title": "Evelyn's Room",
     "data": {"serial": "AB1-US-ABC1234A", "credential": "cred-one-SECRET", "device_type": "455A",
              "name": "Evelyn's Room", "host": "192.168.68.61"}},
    {"domain": "dyson_local", "title": "Office",
     "data": {"serial": "CD2-US-DEF5678B", "credential": "cred-two-SECRET", "device_type": "455",
              "name": "Office", "host": ""}}
  ]}
}"#;

const SECOND: &str = r#"{"data": {"entries": [
    {"domain": "dyson_local", "title": "Den",
     "data": {"serial": "EF3-US-GHI9012C", "credential": "cred-three-SECRET", "device_type": "455",
              "name": "Den", "host": "192.168.68.63"}}
]}}"#;

const VECTOR_CREDENTIAL: &str =
    "sJKBwMhAGU9nAfdiHh4cXXCAm2E+YYPXGU6xp1NFcxX86f7NcRzs75QwCreZKt1SF1dQ9JoCrgj1bSsduaDcZA==";

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

fn lar(dir: &Path, args: &[&str], stdin: &str) -> Out {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(args)
        .arg("--config")
        .arg(dir)
        .env_remove("LAR_CONFIG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(stdin.as_bytes()).unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    Out {
        code: out.status.code().unwrap(),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

/// Stands in for `lar check` on the plugin file: `lar check` runs the plugin's `setup`, which is
/// card DC's and not merged yet. This loads the file with its secrets and applies the plugin's validation.
fn check(dir: &Path) -> Out {
    let result = lar_config::load_plugin(dir, "dyson")
        .map_err(|e| e.to_string())
        .and_then(|c| {
            let mut cfg: lar_plugin_dyson::DysonConfig = c.parse().map_err(|e| e.to_string())?;
            lar_plugin_dyson::validate(&mut cfg).map_err(|e| e.to_string())
        });
    Out {
        code: i32::from(result.is_err()),
        stdout: String::new(),
        stderr: result.err().unwrap_or_default(),
    }
}

fn config_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lar.yaml"), "{}\n").unwrap();
    dir
}

fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap()
}

fn no_secrets(out: &Out) {
    let all = out.all();
    for s in [
        "cred-one-SECRET",
        "cred-two-SECRET",
        "cred-three-SECRET",
        "sgrjjnsk01",
        VECTOR_CREDENTIAL,
    ] {
        assert!(!all.contains(s), "output leaked a secret: {all}");
    }
}

#[test]
fn imports_from_stdin_and_fills_a_host() {
    let dir = config_dir();
    let out = lar(
        dir.path(),
        &[
            "import",
            "dyson",
            "--from",
            "-",
            "--host",
            "CD2-US-DEF5678B=192.168.68.62",
        ],
        ENTRIES,
    );
    assert_eq!(out.code, 0, "{}", out.all());
    no_secrets(&out);
    assert!(
        out.stdout
            .contains("Office (CD2-US-DEF5678B): 192.168.68.62")
    );
    assert!(out.stdout.contains("lar check"));

    let plugin = read(dir.path(), "plugins/dyson.yaml");
    assert!(
        plugin.starts_with("# Imported by `lar import dyson` from Home Assistant (dyson_local)")
    );
    assert!(plugin.contains("temperature_unit: celsius"));
    assert!(plugin.contains("host: \"192.168.68.62\""));
    assert!(!plugin.contains("SECRET"));

    let secrets = read(dir.path(), "secrets.yaml");
    assert!(secrets.contains("dyson_evelyn_s_room_credential: \"cred-one-SECRET\""));
    assert!(secrets.contains("dyson_office_credential: \"cred-two-SECRET\""));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("secrets.yaml"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let checked = check(dir.path());
    assert_eq!(checked.code, 0, "{}", checked.all());
}

#[test]
fn imports_from_a_file_and_reports_a_missing_host() {
    let dir = config_dir();
    let file = dir.path().join("entries.json");
    std::fs::write(&file, ENTRIES).unwrap();
    let out = lar(
        dir.path(),
        &["import", "dyson", "--from", file.to_str().unwrap()],
        "",
    );
    assert_eq!(out.code, 0, "{}", out.all());
    no_secrets(&out);
    assert!(out.stdout.contains("host missing"));
    assert!(out.stdout.contains("--host CD2-US-DEF5678B="));
    assert!(read(dir.path(), "plugins/dyson.yaml").contains("# TODO"));
}

#[test]
fn an_unknown_serial_in_host_fails() {
    let dir = config_dir();
    let out = lar(
        dir.path(),
        &[
            "import",
            "dyson",
            "--from",
            "-",
            "--host",
            "ZZ9-US-NOPE0000=1.2.3.4",
        ],
        ENTRIES,
    );
    assert_eq!(out.code, 1);
    no_secrets(&out);
    assert!(!dir.path().join("plugins/dyson.yaml").exists());
    assert!(!dir.path().join("secrets.yaml").exists());
}

#[test]
fn a_second_import_merges_by_serial_and_keeps_the_unit() {
    let dir = config_dir();
    let first = lar(
        dir.path(),
        &[
            "import",
            "dyson",
            "--from",
            "-",
            "--host",
            "CD2-US-DEF5678B=192.168.68.62",
            "--temperature-unit",
            "fahrenheit",
        ],
        ENTRIES,
    );
    assert_eq!(first.code, 0, "{}", first.all());
    let second = lar(dir.path(), &["import", "dyson", "--from", "-"], SECOND);
    assert_eq!(second.code, 0, "{}", second.all());
    no_secrets(&second);

    let plugin = read(dir.path(), "plugins/dyson.yaml");
    assert!(plugin.contains("temperature_unit: fahrenheit"), "{plugin}");
    let (a, b, c) = (
        plugin.find("AB1-US-ABC1234A").unwrap(),
        plugin.find("CD2-US-DEF5678B").unwrap(),
        plugin.find("EF3-US-GHI9012C").unwrap(),
    );
    assert!(a < b && b < c, "{plugin}");
    assert!(read(dir.path(), "secrets.yaml").contains("dyson_den_credential"));

    // Importing the same device again replaces it rather than duplicating it.
    let third = lar(dir.path(), &["import", "dyson", "--from", "-"], SECOND);
    assert_eq!(third.code, 0, "{}", third.all());
    assert_eq!(
        read(dir.path(), "plugins/dyson.yaml")
            .matches("EF3-US-GHI9012C")
            .count(),
        1
    );
    assert_eq!(check(dir.path()).code, 0);
}

#[test]
fn a_hand_written_file_is_refused_until_forced() {
    let dir = config_dir();
    std::fs::create_dir_all(dir.path().join("plugins")).unwrap();
    let hand = "devices: []\n";
    std::fs::write(dir.path().join("plugins/dyson.yaml"), hand).unwrap();

    let refused = lar(dir.path(), &["import", "dyson", "--from", "-"], SECOND);
    assert_eq!(refused.code, 1);
    assert!(refused.all().contains("--force"), "{}", refused.all());
    assert_eq!(read(dir.path(), "plugins/dyson.yaml"), hand);

    let forced = lar(
        dir.path(),
        &["import", "dyson", "--from", "-", "--force"],
        SECOND,
    );
    assert_eq!(forced.code, 0, "{}", forced.all());
    assert!(read(dir.path(), "plugins/dyson.yaml").contains("EF3-US-GHI9012C"));
}

#[test]
fn the_wifi_route_stores_libdysons_credential() {
    let dir = config_dir();
    let out = lar(
        dir.path(),
        &[
            "import",
            "dyson",
            "--wifi-ssid",
            "DYSON-SZ1-AU-MMZ2666D-455A",
            "--name",
            "Study",
            "--host",
            "192.168.68.70",
        ],
        "sgrjjnsk01\n",
    );
    assert_eq!(out.code, 0, "{}", out.all());
    no_secrets(&out);
    assert!(
        out.stdout.contains("the Wi-Fi sticker") || out.stdout.contains("Study (SZ1-AU-MMZ2666D)")
    );
    assert!(
        read(dir.path(), "secrets.yaml")
            .contains(&format!("dyson_study_credential: \"{VECTOR_CREDENTIAL}\""))
    );
    let plugin = read(dir.path(), "plugins/dyson.yaml");
    assert!(plugin.contains("from the Wi-Fi sticker"));
    assert!(plugin.contains("serial: \"SZ1-AU-MMZ2666D\""));
    assert_eq!(check(dir.path()).code, 0);
}

#[test]
fn the_wifi_route_needs_exactly_one_host() {
    let dir = config_dir();
    let base = [
        "import",
        "dyson",
        "--wifi-ssid",
        "DYSON-SZ1-AU-MMZ2666D-455A",
        "--name",
        "Study",
    ];
    let none = lar(dir.path(), &base, "sgrjjnsk01\n");
    assert_eq!(none.code, 1);
    assert!(none.all().contains("--host"));
    let mut two = base.to_vec();
    two.extend(["--host", "1.2.3.4", "--host", "5.6.7.8"]);
    let out = lar(dir.path(), &two, "sgrjjnsk01\n");
    assert_eq!(out.code, 1);
    no_secrets(&out);
}

#[test]
fn a_bad_ssid_or_missing_config_dir_fails() {
    let dir = config_dir();
    let out = lar(
        dir.path(),
        &[
            "import",
            "dyson",
            "--wifi-ssid",
            "NETGEAR",
            "--name",
            "X",
            "--host",
            "1.2.3.4",
        ],
        "sgrjjnsk01\n",
    );
    assert_eq!(out.code, 1);
    no_secrets(&out);

    let missing = dir.path().join("nope");
    let out = lar(&missing, &["import", "dyson", "--from", "-"], ENTRIES);
    assert_eq!(out.code, 1);
    assert!(!missing.exists());
}
