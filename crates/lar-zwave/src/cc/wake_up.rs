//! Wake Up (0x84): the commands Lar sends, and the reports it reads (card CC).
//! Source: Z-Wave Alliance Application CC specification, Wake Up CC: Interval Set 0x04, Get 0x05,
//! Report 0x06 (3-byte seconds, node id), Notification 0x07, No More Information 0x08.

use super::{CcError, Report, ids};
use crate::NodeId;

const INTERVAL_SET: u8 = 0x04;
const INTERVAL_GET: u8 = 0x05;
const INTERVAL_REPORT: u8 = 0x06;
const NOTIFICATION: u8 = 0x07;
const NO_MORE_INFORMATION: u8 = 0x08;

/// Wake Up No More Information: the sensor may sleep again.
pub fn wake_up_no_more_information() -> Vec<u8> {
    vec![ids::WAKE_UP, NO_MORE_INFORMATION]
}

/// Wake Up Interval Get.
pub fn wake_up_interval_get() -> Vec<u8> {
    vec![ids::WAKE_UP, INTERVAL_GET]
}

/// Wake Up Interval Set: the interval and the node that gets the notifications.
///
/// The interval has 3 bytes on the wire, so values above 0xFF_FFFF are cut to that.
pub fn wake_up_interval_set(seconds: u32, node: NodeId) -> Vec<u8> {
    let s = seconds.min(0x00FF_FFFF).to_be_bytes();
    // Node ids are 8-bit in this phase (D62); a larger id cannot be sent.
    vec![
        ids::WAKE_UP,
        INTERVAL_SET,
        s[1],
        s[2],
        s[3],
        u8::try_from(node).unwrap_or(0),
    ]
}

/// Reads a Wake Up command.
pub(super) fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("wake up"));
    }
    match cmd[1] {
        NOTIFICATION => Ok(Some(Report::WakeUpNotification)),
        INTERVAL_REPORT => {
            if cmd.len() < 6 {
                return Err(CcError::Short("wake up interval report"));
            }
            Ok(Some(Report::WakeUpInterval {
                seconds: u32::from_be_bytes([0, cmd[2], cmd[3], cmd[4]]),
                node: NodeId::from(cmd[5]),
            }))
        }
        _ => Ok(None),
    }
}
