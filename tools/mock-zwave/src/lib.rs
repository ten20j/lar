//! A fake Z-Wave USB stick for Lar's tests and CI (card MK fills the bodies).
//!
//! It has its own frame encoder and does not depend on `lar-zwave`, so the driver is checked
//! against code written separately. It never encrypts: tests that need S2 traffic use
//! `SimNode` from `lar-zwave`.

#![allow(unused_variables)] // bodies are `todo!()` until card MK

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// What the fake stick is like.
#[derive(Clone, Debug)]
pub struct MockConfig {
    /// The home id.
    pub home_id: u32,
    /// The controller's own node id.
    pub own_node: u8,
    /// The library text, such as "Z-Wave 7.21".
    pub library: String,
    /// Chip type and version.
    pub chip: (u8, u8),
    /// The nodes the stick already knows.
    pub nodes: Vec<MockNode>,
    /// The NVM image `NVM Backup/Restore` reads.
    pub nvm: Vec<u8>,
    /// Whether Serial API Setup lists the node id size command.
    pub supports_node_id_setup: bool,
}

/// A node in the fake stick's memory.
#[derive(Clone, Debug)]
pub struct MockNode {
    /// The node id.
    pub id: u8,
    /// The node listens all the time.
    pub listening: bool,
    /// Generic device class.
    pub generic: u8,
    /// Specific device class.
    pub specific: u8,
    /// The command classes in its node information frame.
    pub nif: Vec<u8>,
}

/// A fault to inject into the next exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Do not ACK the next host frame.
    DropNextAck,
    /// Answer the next host frame with NAK.
    NakNext,
    /// Answer the next host frame with CAN.
    CanNext,
    /// Send the next frame with a wrong checksum.
    CorruptNextChecksum,
    /// Answer the next SendData with "not accepted".
    RejectNextSendData,
    /// Answer the next SendData callback with a failure.
    FailNextSendDataCallback,
    /// Wait this long before the next response.
    SlowNextResponse(Duration),
}

/// Answers SendData to a node: returns the frames that node sends back.
pub type Responder = Box<dyn FnMut(u8, &[u8]) -> Vec<Vec<u8>> + Send>;

/// The fake stick's shared state.
#[allow(dead_code)] // read once card MK fills the bodies
struct Inner {
    config: MockConfig,
}

/// The fake stick. Cheap to clone.
#[derive(Clone)]
pub struct MockStick {
    #[allow(dead_code)] // read once card MK fills the bodies
    inner: Arc<Inner>,
}

impl MockStick {
    /// Starts a fake stick on an in-memory stream.
    pub fn spawn(cfg: MockConfig) -> (MockStick, tokio::io::DuplexStream) {
        todo!("card MK")
    }

    /// Starts a fake stick on a pseudo-terminal; returns the path of its follower side.
    pub fn spawn_pty(cfg: MockConfig) -> anyhow::Result<(MockStick, PathBuf)> {
        todo!("card MK")
    }

    /// A node sends `payload` to the controller (function 0x04).
    pub async fn inject(&self, from: u8, payload: &[u8]) {
        todo!("card MK")
    }

    /// A node sends `payload` to the controller as function 0xA8.
    pub async fn inject_bridge(&self, from: u8, payload: &[u8]) {
        todo!("card MK")
    }

    /// Sets how SendData to `node` is answered.
    pub fn set_responder(&self, node: u8, responder: Responder) {
        todo!("card MK")
    }

    /// The next AddNode(any) finds this node.
    pub fn arm_join(&self, node: MockNode) {
        todo!("card MK")
    }

    /// The next RemoveNode(any) removes `id`.
    pub fn arm_leave(&self, id: u8) {
        todo!("card MK")
    }

    /// SendData payloads, in order.
    pub fn sent(&self) -> Vec<(u8, Vec<u8>)> {
        todo!("card MK")
    }

    /// Waits until `count` SendData payloads were seen, or `timeout` passes; returns them.
    pub async fn wait_sent(&self, count: usize, timeout: Duration) -> Vec<(u8, Vec<u8>)> {
        todo!("card MK")
    }

    /// Every function id the host sent, in order.
    pub fn functions(&self) -> Vec<u8> {
        todo!("card MK")
    }

    /// Whether the radio is on.
    pub fn rf_on(&self) -> bool {
        todo!("card MK")
    }

    /// The node id size in bits; starts at 16 to prove the driver sets 8.
    pub fn node_id_bits(&self) -> u8 {
        todo!("card MK")
    }

    /// Injects a fault.
    pub fn fault(&self, fault: Fault) {
        todo!("card MK")
    }

    /// Closes the stream, as if the stick were unplugged.
    pub fn close(&self) {
        todo!("card MK")
    }
}
