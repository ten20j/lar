//! Pairing and removal of a device (D62, D65, D75, card IN). Only `zwave-cli` reaches these.

#![allow(unused_variables)] // bodies are `todo!()` until card IN

use std::time::Duration;

use crate::driver::Controller;
use crate::security::SecurityClass;
use crate::security::bootstrap::GrantPolicy;
use crate::{Error, NodeId};

/// Progress lines for the person pressing buttons: "Waiting for a device: press its button now",
/// "Found node 9"…
pub trait InclusionUi: Send + Sync {
    /// Shows one line.
    fn status(&self, text: &str);
}

/// A device that was paired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Included {
    /// The new node id.
    pub node: NodeId,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
    /// The command classes in its node information frame.
    pub command_classes: Vec<u8>,
    /// The security classes it was granted.
    pub granted: Vec<SecurityClass>,
    /// The highest granted class, which its frames use.
    pub class: Option<SecurityClass>,
    /// The rest of its DSK, to compare with its label.
    pub dsk: Option<String>,
    /// Whether the lifeline was set.
    pub lifeline: bool,
    /// The wake-up interval it reported, in seconds.
    pub wake_up_seconds: Option<u32>,
    /// Its battery level, if it answered.
    pub battery: Option<u8>,
}

/// A device that was removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    /// The node id; `None`: a device left that wasn't in this network.
    pub node: Option<NodeId>,
}

/// Pairs one device with S2, then sets up its lifeline and wake-up interval.
pub(crate) async fn include(
    ctrl: &Controller,
    policy: GrantPolicy,
    wait: Duration,
    ui: &dyn InclusionUi,
) -> Result<Included, Error> {
    todo!("card IN")
}

/// Removes one device from the network.
pub(crate) async fn exclude(
    ctrl: &Controller,
    wait: Duration,
    ui: &dyn InclusionUi,
) -> Result<Removed, Error> {
    todo!("card IN")
}
