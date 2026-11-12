//! `zwave-cli watch`: one line per frame heard from a node.
//!
//! `--capture FILE` writes two kinds of line: `frame` lines (the bytes of each command, from
//! `Controller::subscribe_raw`) and `event` lines (what the driver made of them). The format of a
//! `frame` line is read back by `lar_zwave::testing::parse_capture_line`.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use lar_zwave::cc::ids;
use lar_zwave::cc::{Report, event_name};
use lar_zwave::security::Keys;
use lar_zwave::security::s2::KeyRef;
use lar_zwave::{Event, RawFrame};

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
    // Without --capture nobody subscribes, so the driver copies no frames.
    let mut raw = capture.as_ref().map(|_| ctrl.subscribe_raw());
    if let Some(file) = capture.as_mut() {
        writeln!(
            file,
            "# zwave-cli watch capture, home {}",
            ctrl.info().home_id
        )
        .context("writing the capture file")?;
    }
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
            biased;
            () = &mut deadline => break,
            _ = tokio::signal::ctrl_c() => break,
            // Biased: the driver shows a frame before it sends its event, so the frame line comes first.
            Some(frame) = async {
                match raw.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(file) = capture.as_mut() {
                    writeln!(file, "{} {}", timestamp(), frame_line(&frame))
                        .context("writing the capture file")?;
                }
            }
            event = events.recv() => match event {
                Some(event) => {
                    println!("{} {}", clock(), describe(&event));
                    if let Some(file) = capture.as_mut() {
                        writeln!(file, "{} event {}", timestamp(), capture_line(&event))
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

/// The name of a command class, from its id byte.
fn cc_name(id: u8) -> String {
    match id {
        ids::BASIC => "basic".into(),
        ids::BINARY_SENSOR => "binary_sensor".into(),
        ids::DEVICE_RESET_LOCALLY => "device_reset_locally".into(),
        ids::SUPERVISION => "supervision".into(),
        ids::NOTIFICATION => "notification".into(),
        ids::BATTERY => "battery".into(),
        ids::WAKE_UP => "wake_up".into(),
        ids::ASSOCIATION => "association".into(),
        ids::MULTI_CHANNEL_ASSOCIATION => "multi_channel_association".into(),
        ids::SECURITY_2 => "security_2".into(),
        other => format!("0x{other:02X}"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A `frame` capture line without its time: `frame node=9 cc=security_2 key=s2_authenticated
/// rssi=-61 wire=9f03... plain=7105...`. `cc` names the inner command when there is one.
/// Frames from the driver hold no keys; Lar's own frames and nonce inputs are never shown.
pub(crate) fn frame_line(frame: &RawFrame) -> String {
    let shown = frame.plain.as_deref().unwrap_or(&frame.wire);
    let mut line = format!(
        "frame node={} cc={}",
        frame.node,
        shown.first().map_or_else(|| "none".into(), |b| cc_name(*b))
    );
    match frame.key {
        Some(KeyRef::Class(c)) => line.push_str(&format!(" key={}", c.name())),
        Some(KeyRef::Temp) => line.push_str(" key=temp"),
        None => {}
    }
    if let Some(rssi) = frame.rssi {
        line.push_str(&format!(" rssi={rssi}"));
    }
    line.push_str(&format!(" wire={}", hex(&frame.wire)));
    if let Some(plain) = &frame.plain {
        line.push_str(&format!(" plain={}", hex(plain)));
    }
    line
}

/// A capture line: the decoded event, plus `params=` hex for a notification.
pub(crate) fn capture_line(event: &Event) -> String {
    let mut line = describe(event);
    if let Event::Report {
        report: Report::Notification { params, .. },
        ..
    } = event
    {
        line.push_str(&format!(" params={}", hex(params)));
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
    fn a_frame_line_has_the_wire_bytes_and_the_plain_ones_when_known() {
        let plain = RawFrame {
            node: 3,
            rssi: None,
            wire: vec![0x80, 0x03, 0x50],
            plain: None,
            key: None,
        };
        assert_eq!(frame_line(&plain), "frame node=3 cc=battery wire=800350");
        let secure = RawFrame {
            node: 9,
            rssi: Some(-61),
            wire: vec![0x9F, 0x03, 0xAA],
            plain: Some(vec![0x71, 0x05]),
            key: Some(KeyRef::Class(
                lar_zwave::security::SecurityClass::S2Authenticated,
            )),
        };
        assert_eq!(
            frame_line(&secure),
            "frame node=9 cc=notification key=s2_authenticated rssi=-61 wire=9f03aa plain=7105"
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
