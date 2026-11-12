//! `zwave-cli keys` and the `secrets.yaml` line parser (D70, plan section 5.13).
//!
//! The parser reads only `zwave_s2_*: value` lines and never echoes a value, even in an error.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::{Context, bail};
use lar_zwave::security::{Keys, NetworkKey, Random, SystemRandom};

const ACCESS_CONTROL: &str = "zwave_s2_access_control";
const AUTHENTICATED: &str = "zwave_s2_authenticated";
const UNAUTHENTICATED: &str = "zwave_s2_unauthenticated";

/// Reads the `zwave_s2_*` keys from a secrets file. At least one must be there.
pub(crate) fn read_secrets(path: &Path) -> anyhow::Result<Keys> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let keys = parse_secrets(&text).with_context(|| format!("in {}", path.display()))?;
    if keys.s2_access_control.is_none()
        && keys.s2_authenticated.is_none()
        && keys.s2_unauthenticated.is_none()
    {
        bail!(
            "{} has no zwave_s2_* keys; run `zwave-cli keys --secrets` first",
            path.display()
        );
    }
    Ok(keys)
}

/// Parses the text of a secrets file. Other lines and comments are skipped. An error names the
/// line and the key, never the value.
pub(crate) fn parse_secrets(text: &str) -> anyhow::Result<Keys> {
    let mut keys = Keys::default();
    for (index, line) in text.lines().enumerate() {
        let Some((name, value)) = split_line(line) else {
            continue;
        };
        let slot = match name {
            ACCESS_CONTROL => &mut keys.s2_access_control,
            AUTHENTICATED => &mut keys.s2_authenticated,
            UNAUTHENTICATED => &mut keys.s2_unauthenticated,
            _ => continue,
        };
        if slot.is_some() {
            bail!("line {}: {name} appears twice", index + 1);
        }
        let key = NetworkKey::from_hex(&value)
            .map_err(|_| anyhow::anyhow!("line {}: {name} is not 32 hex digits", index + 1))?;
        *slot = Some(key);
    }
    Ok(keys)
}

/// Splits `name: value` and removes quotes and a trailing comment. `None` for blank lines,
/// comments, indented lines (nested YAML) and anything without a colon.
fn split_line(line: &str) -> Option<(&str, String)> {
    if line.starts_with([' ', '\t', '#']) {
        return None;
    }
    let (name, rest) = line.split_once(':')?;
    let rest = rest.trim();
    let value = match rest.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let inner = &rest[1..];
            let end = inner.find(q)?;
            inner[..end].to_string()
        }
        _ => rest.split(" #").next().unwrap_or("").trim().to_string(),
    };
    Some((name.trim(), value))
}

/// `zwave-cli keys`: appends three new keys. Prints no key.
pub(crate) fn run(secrets: &Path) -> anyhow::Result<()> {
    append_new_keys(secrets, &SystemRandom)?;
    println!(
        "Added {ACCESS_CONTROL}, {AUTHENTICATED} and {UNAUTHENTICATED} to {}.",
        secrets.display()
    );
    println!("Back this file up together with the stick's NVM backup: without the keys,");
    println!("every sensor has to be paired again.");
    Ok(())
}

/// Appends the three lines. The file is created with mode 0600 if it does not exist; an
/// existing file keeps its mode. Refuses if any `zwave_` key is already there.
pub(crate) fn append_new_keys(path: &Path, rng: &dyn Random) -> anyhow::Result<()> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if existing
        .lines()
        .any(|l| !l.starts_with([' ', '\t', '#']) && l.trim_start().starts_with("zwave_"))
    {
        bail!(
            "{} already has zwave_ keys; not changing them (new keys would orphan every paired sensor)",
            path.display()
        );
    }
    let mut block = String::new();
    if !existing.is_empty() && !existing.ends_with('\n') {
        block.push('\n');
    }
    for name in [ACCESS_CONTROL, AUTHENTICATED, UNAUTHENTICATED] {
        block.push_str(&format!(
            "{name}: \"{}\"\n",
            NetworkKey::generate(rng).to_hex()
        ));
    }
    // The mode applies when the file is created, so the keys are never in a world-readable file.
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))?;
    file.write_all(block.as_bytes())
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lar_zwave::security::FixedRandom;
    use std::os::unix::fs::PermissionsExt;

    const K1: &str = "00112233445566778899aabbccddeeff";
    const K2: &str = "ffeeddccbbaa99887766554433221100";

    #[test]
    fn quoted_and_unquoted_values_parse_and_other_lines_are_skipped() {
        let text = format!(
            "# comment\nntfy_token: abc\nzwave_s2_authenticated: \"{K1}\"\n\
             zwave_s2_unauthenticated: '{K2}'\nzwave_s2_access_control: {K1} # note\n\
             nested:\n  zwave_s2_authenticated: not-a-key\n"
        );
        let keys = parse_secrets(&text).unwrap();
        assert_eq!(keys.s2_authenticated.unwrap().to_hex(), K1);
        assert_eq!(keys.s2_unauthenticated.unwrap().to_hex(), K2);
        assert_eq!(keys.s2_access_control.unwrap().to_hex(), K1);
    }

    #[test]
    fn errors_never_echo_a_value() {
        let secret = "SECRETVALUE1234";
        let err = parse_secrets(&format!("zwave_s2_authenticated: \"{secret}\"\n"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("zwave_s2_authenticated") && err.contains("line 1"));
        assert!(!err.contains(secret), "{err}");
        let twice = parse_secrets(&format!(
            "zwave_s2_authenticated: {K1}\nzwave_s2_authenticated: {K2}\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(!twice.contains(K1) && !twice.contains(K2));
    }

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("zwave-cli-keys-{}-{name}", std::process::id()))
    }

    #[test]
    fn append_creates_0600_and_refuses_a_second_run() {
        let path = temp("new");
        let _ = std::fs::remove_file(&path);
        append_new_keys(&path, &FixedRandom::new(1)).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
        let keys = parse_secrets(&text).unwrap();
        assert!(keys.s2_access_control.is_some() && keys.s2_unauthenticated.is_some());
        assert!(append_new_keys(&path, &FixedRandom::new(1)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn append_keeps_existing_lines_and_mode() {
        let path = temp("old");
        std::fs::write(&path, "ntfy_token: abc").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        append_new_keys(&path, &FixedRandom::new(2)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(text.starts_with("ntfy_token: abc\nzwave_s2_access_control: \""));
        assert_eq!(text.lines().count(), 4);
    }
}
