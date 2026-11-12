//! `zwave-cli watch`: one line per frame heard from a node.
//!
//! The driver has no public way to see raw frames, so `--capture` records the decoded events
//! with the bytes they still carry (see the contract change request in card CL's report).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use lar_zwave::Event;
use lar_zwave::cc::{Report, event_name};
use lar_zwave::security::Keys;

use crate::{keys, port};

/// `zwave-cli watch`.
pub(crate) async fn run(
    port: Option<&Path>,
    secrets: Option<&Path>,
    capture: Option<&Path>,
    duration: Option<Duration>,
) -> anyhow::Result<()> {
    let keys = match secrets {
        Some(path) => keys::read_secrets(path)?,
        None => Keys::default(),
    };
    let path = port::choose(port)?;
    // Open the capture file first, so a bad path fails before the stick is touched.
    let mut capture = match capture {
        Some(p) => Some(
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                // Decrypted reports are private.
                .mode(0o600)
                .open(p)
                .with_context(|| format!("opening {}", p.display()))?,
        ),
        None => None,
    };
    let (ctrl, mut events) = port::open_controller(&path, keys).await?;
    eprintln!("Watching {}. Press Ctrl-C to stop.", path.display());

    let deadline = async {
        match duration {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(deadline);
    let mut closed = false;
    loop {
        tokio::select! {
            () = &mut deadline => break,
            _ = tokio::signal::ctrl_c() => break,
            event = events.recv() => match event {
                Some(event) => {
                    println!("{} {}", clock(), describe(&event));
                    if let Some(file) = capture.as_mut() {
                        writeln!(file, "{} {}", timestamp(), capture_line(&event))
                            .context("writing the capture file")?;
                    }
                }
                None => {
                    closed = true;
                    break;
                }
            },
        }
    }
    ctrl.close().await;
    if closed {
        anyhow::bail!("the connection to the stick closed");
    }
    Ok(())
}

fn clock() -> String {
    jiff::Zoned::now().strftime("%H:%M:%S").to_string()
}

fn timestamp() -> String {
    jiff::Timestamp::now().to_string()
}

/// "node 9 s2_authenticated door_open": time is added by the caller.
pub(crate) fn describe(event: &Event) -> String {
    match event {
        Event::Report {
            node,
            class,
            report,
        } => {
            let class = class.map_or("plain", |c| c.name());
            format!("node {node:>3} {class} {}", report_text(report))
        }
        Event::Heard { node } => format!("node {node:>3} heard (nothing to report)"),
        Event::Undecryptable { node, reason } => {
            format!("node {node:>3} undecryptable ({reason})")
        }
    }
}

fn report_text(report: &Report) -> String {
    match report {
        Report::Notification { kind, event, .. } => match event_name(*kind, *event) {
            Some(name) => format!("{name} (notification 0x{kind:02X} event 0x{event:02X})"),
            None => format!("notification 0x{kind:02X} event 0x{event:02X}"),
        },
        Report::Battery { level, low } => {
            if *low {
                "battery low".to_string()
            } else {
                format!("battery {level}%")
            }
        }
        Report::WakeUpNotification => "wake_up".to_string(),
        Report::WakeUpInterval { seconds, node } => {
            format!("wake_up_interval {seconds}s to node {node}")
        }
        Report::Association { group, nodes } => {
            format!("association group {group} nodes {nodes:?}")
        }
        Report::BinarySensor { value } => {
            format!("binary_sensor {}", if *value { "on" } else { "off" })
        }
        Report::Basic { value } => format!("basic 0x{value:02X}"),
        Report::DeviceResetLocally => "device_reset_locally".to_string(),
    }
}

/// A capture line: the decoded event, plus `params=` hex for a notification.
pub(crate) fn capture_line(event: &Event) -> String {
    let mut line = describe(event);
    if let Event::Report {
        report: Report::Notification { params, .. },
        ..
    } = event
    {
        let hex: String = params.iter().map(|b| format!("{b:02x}")).collect();
        line.push_str(&format!(" params={hex}"));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use lar_zwave::security::SecurityClass;

    #[test]
    fn a_door_event_has_a_name_and_its_class() {
        let event = Event::Report {
            node: 9,
            class: Some(SecurityClass::S2Authenticated),
            report: Report::Notification {
                kind: 0x06,
                event: 0x16,
                params: vec![],
            },
        };
        let text = describe(&event);
        assert!(
            text.contains("node   9 s2_authenticated door_open"),
            "{text}"
        );
    }

    #[test]
    fn plain_battery_and_params_hex() {
        let battery = Event::Report {
            node: 3,
            class: None,
            report: Report::Battery {
                level: 80,
                low: false,
            },
        };
        assert_eq!(describe(&battery), "node   3 plain battery 80%");
        let note = Event::Report {
            node: 3,
            class: None,
            report: Report::Notification {
                kind: 7,
                event: 0,
                params: vec![0x03, 0xAB],
            },
        };
        assert!(capture_line(&note).ends_with("params=03ab"));
    }
}
