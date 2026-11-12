//! The controller: start-up, event routing and the public handle (card DR).
//! `backup_nvm`, `include` and `exclude` delegate to `backup` and `inclusion`.

#![allow(unused_variables)] // bodies are `todo!()` until card DR

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::cc::Report;
use crate::inclusion::{self, Included, InclusionUi, Removed};
use crate::security::bootstrap::GrantPolicy;
use crate::security::{Keys, Random, SecurityClass};
use crate::serial::link::{Link, Timings};
use crate::{Error, HomeId, NodeId, backup};

/// How to open the stick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerConfig {
    /// The serial port.
    pub port: PathBuf,
    /// The S2 keys Lar has.
    pub keys: Keys,
    /// D63: known classes; others are learned by trying each key.
    pub security: BTreeMap<NodeId, SecurityClass>,
    /// Link layer timings.
    pub timings: Timings,
}

/// What the stick told us at start-up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControllerInfo {
    /// The network's home id.
    pub home_id: HomeId,
    /// The controller's own node id.
    pub own_node: NodeId,
    /// The library text, such as "Z-Wave 7.21".
    pub library: String,
    /// Chip type and version.
    pub chip: (u8, u8),
    /// Manufacturer id.
    pub manufacturer_id: u16,
    /// Product type.
    pub product_type: u16,
    /// Product id.
    pub product_id: u16,
    /// The RF region, if the stick reports it.
    pub rf_region: Option<u8>,
    /// Every node in the stick's memory.
    pub nodes: Vec<NodeInfo>,
}

/// A node as the stick knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeInfo {
    /// The node id.
    pub id: NodeId,
    /// The node listens all the time.
    pub listening: bool,
    /// The node wakes for beams (FLiRS).
    pub frequent_listening: bool,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
}

/// What the driver counted for one node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeStats {
    /// The node id.
    pub id: NodeId,
    /// The node's security class, if known.
    pub class: Option<SecurityClass>,
    /// When the node last spoke, in any way.
    pub last_heard: Option<tokio::time::Instant>,
    /// Frames received.
    pub frames: u64,
    /// Frames that could not be decrypted.
    pub decrypt_failures: u64,
    /// Plain frames dropped because the node is known to use S2.
    pub plain_dropped: u64,
    /// Replies to the node that failed.
    pub replies_failed: u64,
}

/// One per frame from a node.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A report from a node.
    Report {
        /// The node.
        node: NodeId,
        /// The class the frame was protected with; `None` if unprotected.
        class: Option<SecurityClass>,
        /// The report.
        report: Report,
    },
    /// The node spoke, but there was no report to pass on (nonces, unused commands, dropped plain frames).
    Heard {
        /// The node.
        node: NodeId,
    },
    /// A frame from the node could not be decrypted.
    Undecryptable {
        /// The node.
        node: NodeId,
        /// Why, for the log.
        reason: String,
    },
}

/// What a [`Controller`] shares between its clones.
pub(crate) struct Inner {
    /// The link to the stick; `backup` and `inclusion` use it.
    pub(crate) link: Link,
}

/// A handle to an open stick. Cheap to clone.
#[derive(Clone)]
pub struct Controller {
    pub(crate) inner: Arc<Inner>,
}

impl Controller {
    /// Opens the port and runs the start-up sequence (card DR). Talks to no node.
    pub async fn open(
        cfg: ControllerConfig,
        rng: Arc<dyn Random>,
    ) -> Result<(Controller, mpsc::Receiver<Event>), Error> {
        todo!("card DR")
    }

    /// The same over any byte stream: tests and `mock-zwave`.
    pub async fn open_stream<S>(
        stream: S,
        cfg: ControllerConfig,
        rng: Arc<dyn Random>,
    ) -> Result<(Controller, mpsc::Receiver<Event>), Error>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        todo!("card DR")
    }

    /// What the stick said at start-up.
    pub fn info(&self) -> ControllerInfo {
        todo!("card DR")
    }

    /// Counters for every node heard from so far.
    pub async fn stats(&self) -> Vec<NodeStats> {
        todo!("card DR")
    }

    /// D69: reads the stick's NVM. The body is `backup::read_nvm` (card BK).
    pub async fn backup_nvm(
        &self,
        progress: &(dyn Fn(usize, usize) + Send + Sync),
    ) -> Result<Vec<u8>, Error> {
        backup::read_nvm(&self.inner.link, progress).await
    }

    /// D62, D65: pairs one device. The body is `inclusion::include` (card IN).
    pub async fn include(
        &self,
        policy: GrantPolicy,
        wait: Duration,
        ui: &dyn InclusionUi,
    ) -> Result<Included, Error> {
        inclusion::include(self, policy, wait, ui).await
    }

    /// D62: removes one device. The body is `inclusion::exclude` (card IN).
    pub async fn exclude(&self, wait: Duration, ui: &dyn InclusionUi) -> Result<Removed, Error> {
        inclusion::exclude(self, wait, ui).await
    }

    /// Closes the port; the event receiver then ends.
    pub async fn close(&self) {
        todo!("card DR")
    }
}
