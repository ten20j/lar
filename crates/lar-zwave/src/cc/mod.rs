//! Command classes this phase uses: bytes to reports, and the few commands Lar sends (card CC).
//! One file per class; this file holds the shared types and the dispatch.

pub mod association;
pub mod basic;
pub mod battery;
pub mod binary_sensor;
pub mod device_reset;
pub mod multi_channel_association;
pub mod notification;
pub mod supervision;
pub mod wake_up;

pub use association::{association_get, association_set};
pub use battery::battery_get;
pub use multi_channel_association::{multi_channel_association_get, multi_channel_association_set};
pub use notification::event_name;
pub use supervision::{SupervisionGet, parse_supervision_get, supervision_report_success};
pub use wake_up::{wake_up_interval_get, wake_up_interval_set, wake_up_no_more_information};

use crate::NodeId;

/// Command class ids.
pub mod ids {
    /// Basic.
    pub const BASIC: u8 = 0x20;
    /// Binary Sensor.
    pub const BINARY_SENSOR: u8 = 0x30;
    /// Device Reset Locally.
    pub const DEVICE_RESET_LOCALLY: u8 = 0x5A;
    /// Supervision.
    pub const SUPERVISION: u8 = 0x6C;
    /// Notification.
    pub const NOTIFICATION: u8 = 0x71;
    /// Battery.
    pub const BATTERY: u8 = 0x80;
    /// Wake Up.
    pub const WAKE_UP: u8 = 0x84;
    /// Association.
    pub const ASSOCIATION: u8 = 0x85;
    /// Multi Channel Association.
    pub const MULTI_CHANNEL_ASSOCIATION: u8 = 0x8E;
    /// Security 2.
    pub const SECURITY_2: u8 = 0x9F;
}

/// A report this phase uses, after S2 and Supervision are removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// A Notification Report (type, event, event parameters).
    Notification {
        /// The notification type (see [`notification`]).
        kind: u8,
        /// The event.
        event: u8,
        /// The event parameters.
        params: Vec<u8>,
    },
    /// A Battery Report; 0xFF ("low") becomes level 0 with `low` true.
    Battery {
        /// 0 to 100.
        level: u8,
        /// The sensor said "low battery".
        low: bool,
    },
    /// The node woke up.
    WakeUpNotification,
    /// A Wake Up Interval Report.
    WakeUpInterval {
        /// The interval, in seconds.
        seconds: u32,
        /// The node that gets the wake-up notifications.
        node: NodeId,
    },
    /// An Association Report; plain and Multi Channel reports both map here.
    Association {
        /// The group.
        group: u8,
        /// The nodes in the group.
        nodes: Vec<NodeId>,
    },
    /// A Binary Sensor Report.
    BinarySensor {
        /// The sensor's value.
        value: bool,
    },
    /// A Basic Set or Report.
    Basic {
        /// The value.
        value: u8,
    },
    /// The node was reset by its owner.
    DeviceResetLocally,
}

/// Why a command could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CcError {
    /// The command has fewer bytes than its class needs.
    #[error("command too short: {0}")]
    Short(&'static str),
    /// The command has a value it must not have.
    #[error("bad command: {0}")]
    Bad(String),
}

/// Reads one command. `Ok(None)`: a command this phase doesn't use.
pub fn parse(cmd: &[u8]) -> Result<Option<Report>, CcError> {
    // Every class has a 1-byte class id and a 1-byte command id.
    if cmd.len() < 2 {
        return Err(CcError::Short("command class and command"));
    }
    match cmd[0] {
        ids::BASIC => basic::parse(cmd),
        ids::BINARY_SENSOR => binary_sensor::parse(cmd),
        ids::DEVICE_RESET_LOCALLY => device_reset::parse(cmd),
        ids::NOTIFICATION => notification::parse_report(cmd),
        ids::BATTERY => battery::parse(cmd),
        ids::WAKE_UP => wake_up::parse(cmd),
        ids::ASSOCIATION => association::parse(cmd),
        ids::MULTI_CHANNEL_ASSOCIATION => multi_channel_association::parse(cmd),
        _ => Ok(None),
    }
}
