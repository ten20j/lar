//! Notification (0x71): notification types, event names and the report parser (card CC).
//!
//! Sources: Z-Wave Alliance Application CC specification, Notification CC v8 (Report layout);
//! the Alliance's notification types and events list, as mirrored by Z-Wave JS
//! `packages/core/src/registries/Notifications.ts`.

use super::{CcError, Report};

/// Heat Alarm.
pub const HEAT: u8 = 0x04;
/// Water Alarm.
pub const WATER: u8 = 0x05;
/// Access Control.
pub const ACCESS_CONTROL: u8 = 0x06;
/// Home Security.
pub const HOME_SECURITY: u8 = 0x07;
/// Power Management.
pub const POWER_MANAGEMENT: u8 = 0x08;

/// The Notification Report command id.
const REPORT: u8 = 0x05;

/// Reads a Notification Report.
///
/// Layout (v3 and later): class, command, v1 alarm type, v1 alarm level, Zensor-Net source node,
/// status, notification type, event, flags (bit 7 = sequence number follows, bits 4..0 = number of
/// parameter bytes), parameters, then the optional sequence number.
/// `Ok(None)`: some other Notification command, or a v1 alarm report (no notification type).
pub(super) fn parse_report(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("notification"));
    }
    if cmd[1] != REPORT {
        return Ok(None);
    }
    // A v1/v2-style alarm report has only the alarm type and level (4 bytes) and no
    // notification type. Lar uses the notification type, so it skips these.
    if cmd.len() < 8 {
        return if cmd.len() >= 4 {
            Ok(None)
        } else {
            Err(CcError::Short("notification report"))
        };
    }
    let kind = cmd[6];
    if kind == 0 {
        return Ok(None);
    }
    let event = cmd[7];
    // A report with no flags byte (some v2 senders) has no parameters.
    let params = match cmd.get(8) {
        None => Vec::new(),
        Some(flags) => {
            let n = usize::from(flags & 0x1F);
            let end = 9 + n;
            if cmd.len() < end {
                return Err(CcError::Short("notification parameters"));
            }
            // The sequence number, if flagged, comes after and is not needed.
            if flags & 0x80 != 0 && cmd.len() < end + 1 {
                return Err(CcError::Short("notification sequence number"));
            }
            cmd[9..end].to_vec()
        }
    };
    Ok(Some(Report::Notification {
        kind,
        event,
        params,
    }))
}

/// For `zwave-cli watch`: "door_open", "door_closed", "tamper", "leak", "underheat", "idle"…
pub fn event_name(kind: u8, event: u8) -> Option<&'static str> {
    // Event 0x00 is "state idle" for every type (the parameter names the event that ended).
    if event == 0x00 && kind != 0 {
        return Some("idle");
    }
    match (kind, event) {
        (ACCESS_CONTROL, 0x16) => Some("door_open"),
        (ACCESS_CONTROL, 0x17) => Some("door_closed"),
        (HOME_SECURITY, 0x01 | 0x02) => Some("intrusion"),
        (HOME_SECURITY, 0x03) => Some("tamper"),
        (HOME_SECURITY, 0x09) => Some("tamper_moved"),
        (WATER, 0x01 | 0x02) => Some("leak"),
        (HEAT, 0x01 | 0x02) => Some("overheat"),
        (HEAT, 0x05 | 0x06) => Some("underheat"),
        (HEAT, 0x03 | 0x04) => Some("rapid_rise"),
        (HEAT, 0x0C | 0x0D) => Some("rapid_fall"),
        (POWER_MANAGEMENT, 0x0A) => Some("battery_replace_soon"),
        (POWER_MANAGEMENT, 0x0B) => Some("battery_replace_now"),
        _ => None,
    }
}
