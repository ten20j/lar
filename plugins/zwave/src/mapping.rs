//! D68: how a report from a node becomes entity updates. Pure functions, no clock and no I/O.

use lar_zwave::cc::{Report, notification};

use crate::{Kind, Role};

/// A new value for one role of a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// Which entity of the node changes.
    pub role: Role,
    /// The new state: `on`, `off`, or a battery percentage.
    pub state: String,
    /// Battery only: the sensor said "low" (0xFF).
    pub low_battery: bool,
}

/// What a report means for the plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mapped {
    /// Entity changes, possibly none that this node kind has an entity for.
    Updates(Vec<Update>),
    /// The node says it was reset at the device (health `Degraded`).
    Reset,
    /// Nothing to publish; the node was only heard.
    Nothing,
}

fn switch(role: Role, on: bool) -> Mapped {
    Mapped::Updates(vec![Update {
        role,
        state: if on { "on" } else { "off" }.into(),
        low_battery: false,
    }])
}

/// The entity a Binary Sensor or Basic report moves: the main one of the node's kind.
fn main_role(kind: Kind) -> Role {
    match kind {
        Kind::Contact => Role::Door,
        Kind::Leak => Role::Leak,
    }
}

/// Maps a report from a node of this `kind`. Roles the node has no entity for are dropped by
/// the caller, so a leak sensor that sends a door event is simply ignored there.
pub fn map_report(kind: Kind, report: &Report) -> Mapped {
    match report {
        Report::Notification {
            kind: ty,
            event,
            params,
        } => match (*ty, *event) {
            // Access Control: 0x16 "window/door is open", 0x17 "closed".
            (notification::ACCESS_CONTROL, 0x16) => switch(Role::Door, true),
            (notification::ACCESS_CONTROL, 0x17) => switch(Role::Door, false),
            // Home Security as a door: the Ring Contact Sensor Gen 2 sends this, not Access
            // Control (observed 2026-11-12). The Z-Wave Alliance notification list has
            // Home Security 0x01 / 0x02 = intrusion (with / without location): door open.
            // Closing is idle (0x00) whose first parameter is the intrusion event that ended.
            // An idle with no parameter is ambiguous and stays "heard" (see the tamper arm).
            // A leak sensor has no door, so these stay unmapped there.
            (notification::HOME_SECURITY, 0x01 | 0x02) if kind == Kind::Contact => {
                switch(Role::Door, true)
            }
            (notification::HOME_SECURITY, 0x00)
                if kind == Kind::Contact && matches!(params.first(), Some(0x01 | 0x02)) =>
            {
                switch(Role::Door, false)
            }
            // Home Security: 0x03 "tampering, product cover removed"; idle with parameter 0x03.
            (notification::HOME_SECURITY, 0x03) => switch(Role::Tamper, true),
            (notification::HOME_SECURITY, 0x00) if params.first() == Some(&0x03) => {
                switch(Role::Tamper, false)
            }
            // Water Alarm: 0x01 leak with location, 0x02 leak without; 0x00 idle.
            (notification::WATER, 0x01 | 0x02) => switch(Role::Leak, true),
            (notification::WATER, 0x00) => switch(Role::Leak, false),
            // Heat Alarm: 0x05 / 0x06 under heat. Idle clears it unless its parameter names
            // some other heat event. 0x0C and 0x0D (rapid fall) are not in D68: heard only.
            (notification::HEAT, 0x05 | 0x06) => switch(Role::Freeze, true),
            (notification::HEAT, 0x00) if params.first().is_none_or(|p| matches!(p, 5 | 6)) => {
                switch(Role::Freeze, false)
            }
            _ => Mapped::Nothing,
        },
        Report::Battery { level, low } => Mapped::Updates(vec![Update {
            role: Role::Battery,
            state: level.to_string(),
            low_battery: *low,
        }]),
        Report::BinarySensor { value } => switch(main_role(kind), *value),
        Report::Basic { value } => switch(main_role(kind), *value != 0),
        Report::DeviceResetLocally => Mapped::Reset,
        Report::WakeUpNotification | Report::WakeUpInterval { .. } | Report::Association { .. } => {
            Mapped::Nothing
        }
    }
}
