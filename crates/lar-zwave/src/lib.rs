//! A native Z-Wave controller driver: the Serial API to a USB stick, and S2 security.
//!
//! This crate has no dependency on any other `lar-*` crate (main plan section 7), so it is
//! useful without Lar. Phase 5 plan section 5 holds the contracts.

pub mod api;
pub mod cc;
pub mod security;
pub mod serial;

mod backup;
mod driver;
mod inclusion;
/// `SimNode`, a fake sensor for tests: card DR (`mod.rs`), card IN (`join.rs`).
#[doc(hidden)]
pub mod testing;

pub use driver::{
    Controller, ControllerConfig, ControllerInfo, Event, NodeInfo, NodeStats, RawFrame,
};
pub use inclusion::{Included, InclusionUi, Removed};
pub use security::bootstrap::GrantPolicy;
pub use serial::link::Timings;

use std::fmt;

/// A node id. Classic nodes are 1..=232; u16 leaves room for Long Range later.
pub type NodeId = u16;

/// The network's home id; `Display` prints 8 upper-case hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HomeId(pub u32);

impl fmt::Display for HomeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08X}", self.0)
    }
}

/// Why talking to the stick failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum Error {
    /// The port could not be opened.
    #[error("cannot open {path}: {reason}")]
    Open {
        /// The port that was tried.
        path: String,
        /// What the operating system said.
        reason: String,
    },
    /// Another program holds the port.
    #[error("{0} is busy: another program has the stick open")]
    Busy(String),
    /// The stick did not answer within its time limit; the text says what was waited for.
    #[error("the stick did not answer in time ({0})")]
    Timeout(&'static str),
    /// The stick refused a command; the text says which.
    #[error("the stick refused {0}")]
    Rejected(&'static str),
    /// The stick sent bytes the driver cannot make sense of.
    #[error("unexpected data from the stick: {0}")]
    Protocol(String),
    /// Pairing or removal failed.
    #[error("pairing failed: {0}")]
    Inclusion(String),
    /// The link to the stick is closed.
    #[error("the connection to the stick is closed")]
    Closed,
}
