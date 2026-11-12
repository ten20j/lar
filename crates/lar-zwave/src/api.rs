//! The Serial API: function ids, the list of functions the host may send (D62), and one
//! builder and one parser per function (card FR). Every parser assumes 8-bit node ids.

#![allow(unused_variables)] // bodies are `todo!()` until card FR

use crate::serial::frame::Frame;
use crate::{Error, HomeId, NodeId};

/// Serial API function ids.
pub mod func {
    /// Serial API Get Init Data.
    pub const GET_SERIAL_API_INIT_DATA: u8 = 0x02;
    /// A frame received from a node.
    pub const APPLICATION_COMMAND_HANDLER: u8 = 0x04;
    /// Get Controller Capabilities.
    pub const GET_CONTROLLER_CAPABILITIES: u8 = 0x05;
    /// Serial API Get Capabilities.
    pub const GET_SERIAL_API_CAPABILITIES: u8 = 0x07;
    /// Serial API Setup (RF region, node id size).
    pub const SERIAL_API_SETUP: u8 = 0x0B;
    /// Set RF Receive Mode: the radio on or off.
    pub const SET_RF_RECEIVE_MODE: u8 = 0x10;
    /// Send Data to a node.
    pub const SEND_DATA: u8 = 0x13;
    /// Get Version.
    pub const GET_VERSION: u8 = 0x15;
    /// Memory Get Id: home id and own node id.
    pub const MEMORY_GET_ID: u8 = 0x20;
    /// NVM Backup/Restore.
    pub const NVM_BACKUP_RESTORE: u8 = 0x2E;
    /// Get Node Protocol Info.
    pub const GET_NODE_PROTOCOL_INFO: u8 = 0x41;
    /// Application Update (node information frames and similar).
    pub const APPLICATION_UPDATE: u8 = 0x49;
    /// Add Node To Network.
    pub const ADD_NODE_TO_NETWORK: u8 = 0x4A;
    /// Remove Node From Network.
    pub const REMOVE_NODE_FROM_NETWORK: u8 = 0x4B;
    /// A frame received from a node, bridge-controller form.
    pub const BRIDGE_APPLICATION_COMMAND_HANDLER: u8 = 0xA8;
}

/// D62: the only functions the host ever sends.
pub const ALLOWED: &[u8] = &[
    0x02, 0x05, 0x07, 0x0B, 0x10, 0x13, 0x15, 0x20, 0x2E, 0x41, 0x4A, 0x4B,
];

/// What Serial API Get Capabilities returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialApiCapabilities {
    /// Application version (major, minor).
    pub app_version: (u8, u8),
    /// Manufacturer id.
    pub manufacturer_id: u16,
    /// Product type.
    pub product_type: u16,
    /// Product id.
    pub product_id: u16,
    /// The function ids the stick supports.
    pub supported: Vec<u8>,
}

/// What Get Version returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// The library text, such as "Z-Wave 7.21".
    pub library: String,
    /// The library type byte.
    pub library_type: u8,
}

/// What Serial API Get Init Data returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InitData {
    /// The Serial API version.
    pub api_version: u8,
    /// The capabilities byte.
    pub capabilities: u8,
    /// The node ids from the bitmask.
    pub nodes: Vec<NodeId>,
    /// Chip type.
    pub chip_type: u8,
    /// Chip version.
    pub chip_version: u8,
}

/// What Get Node Protocol Info returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeProtocolInfo {
    /// The node listens all the time.
    pub listening: bool,
    /// The node wakes for beams (FLiRS).
    pub frequently_listening: bool,
    /// The basic device class.
    pub basic: u8,
    /// The generic device class.
    pub generic: u8,
    /// The specific device class.
    pub specific: u8,
}

/// How a SendData ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxStatus {
    /// The node ACKed.
    Ok,
    /// The node did not ACK.
    NoAck,
    /// The transmission failed.
    Fail,
    /// The route was not found.
    NoRoute,
    /// Any other status byte.
    Other(u8),
}

/// An NVM Backup/Restore operation. There is no write (D62).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvmOp {
    /// Open the NVM for reading.
    Open,
    /// Read `len` bytes at `offset`.
    Read {
        /// Where to start.
        offset: u32,
        /// How many bytes.
        len: u8,
    },
    /// Close the NVM.
    Close,
}

/// A reply to an NVM operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NvmReply {
    /// The status byte (0 is OK; the end of the NVM has its own value).
    pub status: u8,
    /// The NVM size, in the reply to Open.
    pub size: u32,
    /// The bytes read, in the reply to Read.
    pub data: Vec<u8>,
}

/// What mode Add Node To Network starts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddMode {
    /// Any device, high power, network wide.
    Any,
    /// Stop pairing.
    Stop,
}

/// A status callback of Add Node To Network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddStatus {
    /// The stick waits for a device.
    Ready,
    /// A device was found.
    NodeFound,
    /// Adding a slave node, with its node information frame.
    AddingSlave {
        /// The new node id.
        node: NodeId,
        /// Generic device class.
        generic: u8,
        /// Specific device class.
        specific: u8,
        /// The command classes in the node information frame.
        command_classes: Vec<u8>,
    },
    /// The protocol part is done.
    ProtocolDone,
    /// All done.
    Done {
        /// The node id.
        node: NodeId,
    },
    /// Pairing failed.
    Failed,
    /// Any other status byte.
    Other(u8),
}

/// What mode Remove Node From Network starts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoveMode {
    /// Any device.
    Any,
    /// Stop removal.
    Stop,
}

/// A status callback of Remove Node From Network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveStatus {
    /// The stick waits for a device.
    Ready,
    /// A device was found.
    NodeFound,
    /// Removing a slave node.
    RemovingSlave {
        /// The node id; 0 if the device was not in this network.
        node: NodeId,
    },
    /// Removing a controller.
    RemovingController {
        /// The node id.
        node: NodeId,
    },
    /// All done.
    Done {
        /// The node id; 0 if the device was not in this network.
        node: NodeId,
    },
    /// Removal failed.
    Failed,
    /// Any other status byte.
    Other(u8),
}

/// A frame from a node, from function 0x04 or 0xA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplicationCommand {
    /// The sending node.
    pub source: NodeId,
    /// The receive-status byte.
    pub rx_status: u8,
    /// The command (command class, command, parameters).
    pub payload: Vec<u8>,
    /// Signal strength, if the stick sent it.
    pub rssi: Option<i8>,
}

/// Serial API Get Capabilities.
pub fn get_serial_api_capabilities() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`get_serial_api_capabilities`].
pub fn parse_serial_api_capabilities(frame: &Frame) -> Result<SerialApiCapabilities, Error> {
    todo!("card FR")
}

/// Get Version.
pub fn get_version() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`get_version`].
pub fn parse_version(frame: &Frame) -> Result<Version, Error> {
    todo!("card FR")
}

/// Memory Get Id.
pub fn memory_get_id() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`memory_get_id`].
pub fn parse_memory_get_id(frame: &Frame) -> Result<(HomeId, NodeId), Error> {
    todo!("card FR")
}

/// Get Controller Capabilities.
pub fn get_controller_capabilities() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`get_controller_capabilities`].
pub fn parse_controller_capabilities(frame: &Frame) -> Result<u8, Error> {
    todo!("card FR")
}

/// Serial API Get Init Data.
pub fn get_init_data() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`get_init_data`].
pub fn parse_init_data(frame: &Frame) -> Result<InitData, Error> {
    todo!("card FR")
}

/// Get Node Protocol Info.
pub fn get_node_protocol_info(node: NodeId) -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`get_node_protocol_info`].
pub fn parse_node_protocol_info(frame: &Frame) -> Result<NodeProtocolInfo, Error> {
    todo!("card FR")
}

/// Serial API Setup: which sub-commands the stick supports.
pub fn setup_supported() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`setup_supported`] into the supported sub-command ids.
pub fn parse_setup_supported(frame: &Frame) -> Result<Vec<u8>, Error> {
    todo!("card FR")
}
/// Serial API Setup: read the RF region.
pub fn setup_rf_region() -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`setup_rf_region`].
pub fn parse_setup_rf_region(frame: &Frame) -> Result<u8, Error> {
    todo!("card FR")
}
/// Serial API Setup: use 8-bit node ids.
pub fn setup_node_id_type_8bit() -> Frame {
    todo!("card FR")
}
/// Parses the reply to a Serial API Setup command that only says OK or not.
pub fn parse_setup_ok(frame: &Frame) -> Result<bool, Error> {
    todo!("card FR")
}

/// Set RF Receive Mode: the radio on or off.
pub fn set_rf_receive_mode(on: bool) -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`set_rf_receive_mode`].
pub fn parse_rf_receive_mode(frame: &Frame) -> Result<bool, Error> {
    todo!("card FR")
}

/// Send Data to a node.
pub fn send_data(node: NodeId, payload: &[u8], tx_options: u8, callback_id: u8) -> Frame {
    todo!("card FR")
}
/// Parses the response to [`send_data`]: whether the stick accepted it.
pub fn parse_send_data_response(frame: &Frame) -> Result<bool, Error> {
    todo!("card FR")
}
/// Parses the callback of [`send_data`]: the callback id and how it ended.
pub fn parse_send_data_callback(frame: &Frame) -> Result<(u8, TxStatus), Error> {
    todo!("card FR")
}

/// NVM Backup/Restore.
pub fn nvm(op: NvmOp) -> Frame {
    todo!("card FR")
}
/// Parses the reply to [`nvm`].
pub fn parse_nvm(frame: &Frame) -> Result<NvmReply, Error> {
    todo!("card FR")
}

/// Add Node To Network. The high-power and network-wide flags are set.
pub fn add_node(mode: AddMode) -> Frame {
    todo!("card FR")
}
/// Parses a status callback of [`add_node`].
pub fn parse_add_node_status(frame: &Frame) -> Result<AddStatus, Error> {
    todo!("card FR")
}

/// Remove Node From Network.
pub fn remove_node(mode: RemoveMode) -> Frame {
    todo!("card FR")
}
/// Parses a status callback of [`remove_node`].
pub fn parse_remove_node_status(frame: &Frame) -> Result<RemoveStatus, Error> {
    todo!("card FR")
}

/// Parses a frame from a node (function 0x04 or 0xA8).
pub fn parse_application_command(frame: &Frame) -> Result<ApplicationCommand, Error> {
    todo!("card FR")
}
