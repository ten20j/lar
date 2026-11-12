//! Choosing the serial port and opening the stick (plan section 5.13, D74).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, bail};
use lar_zwave::security::{Keys, SystemRandom};
use lar_zwave::{Controller, ControllerConfig, Error, Event, Timings};
use tokio::sync::mpsc;

/// The port to use: `explicit` if given, otherwise the only stick found on this machine.
pub(crate) fn choose(explicit: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    pick(scan(Path::new("/dev"), Path::new("/dev/serial/by-id")))
}

/// Looks for sticks: `cu.usbserial-*` and `cu.usbmodem*` in `dev`, everything in `by_id`.
pub(crate) fn scan(dev: &Path, by_id: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let names = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    };
    for path in names(dev) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with("cu.usbserial-") || name.starts_with("cu.usbmodem") {
            found.push(path);
        }
    }
    found.extend(names(by_id));
    found.sort();
    found
}

/// Exactly one candidate is a choice; none or several is an error that lists them.
pub(crate) fn pick(mut found: Vec<PathBuf>) -> anyhow::Result<PathBuf> {
    match found.len() {
        0 => bail!(
            "no Z-Wave stick found (looked for /dev/cu.usbserial-*, /dev/cu.usbmodem* and \
             /dev/serial/by-id/*); plug it in or pass --port PATH"
        ),
        1 => Ok(found.remove(0)),
        _ => {
            let list: Vec<String> = found.iter().map(|p| format!("  {}", p.display())).collect();
            bail!(
                "more than one serial port could be the stick; pass --port with one of:\n{}",
                list.join("\n")
            )
        }
    }
}

/// Turns a driver error into a message for Jim.
pub(crate) fn explain(e: Error) -> anyhow::Error {
    match e {
        Error::Busy(_) => {
            anyhow::anyhow!("the stick is busy (is the Lar service running with the zwave plugin?)")
        }
        other => anyhow::Error::new(other),
    }
}

/// Opens the stick with these keys. No node classes are given: the driver learns them (D63).
pub(crate) async fn open_controller(
    port: &Path,
    keys: Keys,
) -> anyhow::Result<(Controller, mpsc::Receiver<Event>)> {
    let cfg = ControllerConfig {
        port: port.to_path_buf(),
        keys,
        security: BTreeMap::new(),
        timings: Timings::default(),
    };
    Controller::open(cfg, Arc::new(SystemRandom))
        .await
        .map_err(explain)
        .with_context(|| format!("opening {}", port.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn one_candidate_is_chosen() {
        assert_eq!(
            pick(paths(&["/dev/cu.usbserial-1"])).unwrap(),
            PathBuf::from("/dev/cu.usbserial-1")
        );
    }

    #[test]
    fn none_or_several_stop_and_list() {
        let none = pick(Vec::new()).unwrap_err().to_string();
        assert!(none.contains("--port"));
        let two = pick(paths(&["/dev/cu.usbserial-1", "/dev/cu.usbmodem2"]))
            .unwrap_err()
            .to_string();
        assert!(two.contains("/dev/cu.usbserial-1") && two.contains("/dev/cu.usbmodem2"));
    }

    #[test]
    fn scan_matches_only_stick_names() {
        let root = std::env::temp_dir().join(format!("zwave-cli-port-{}", std::process::id()));
        let dev = root.join("dev");
        let by_id = root.join("by-id");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::create_dir_all(&by_id).unwrap();
        for name in [
            "cu.usbserial-110",
            "cu.usbmodem14",
            "cu.Bluetooth-Incoming-Port",
            "tty.usbserial-110",
        ] {
            std::fs::write(dev.join(name), b"").unwrap();
        }
        std::fs::write(by_id.join("usb-Zooz_ZST10"), b"").unwrap();
        let found = scan(&dev, &by_id);
        let _ = std::fs::remove_dir_all(&root);
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            ["usb-Zooz_ZST10", "cu.usbmodem14", "cu.usbserial-110"]
        );
        // A missing directory is not an error.
        assert!(scan(&root.join("nope"), &root.join("nope2")).is_empty());
    }
}
