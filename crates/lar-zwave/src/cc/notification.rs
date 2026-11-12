//! Notification (0x71): notification types and event names (card CC). The report parser for
//! this class is added here by card CC and called from `cc::parse`.

#![allow(unused_variables)] // bodies are `todo!()` until card CC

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

/// For `zwave-cli watch`: "door_open", "door_closed", "tamper", "leak", "underheat", "idle"…
pub fn event_name(kind: u8, event: u8) -> Option<&'static str> {
    todo!("card CC")
}
