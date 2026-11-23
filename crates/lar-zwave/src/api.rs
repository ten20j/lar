//! The Serial API: function ids, the list of functions the host may send (D62), and one
//! builder and one parser per function (card FR). Every parser assumes 8-bit node ids.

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
    /// Serial API Soft Reset: the stick's Z-Wave chip restarts (D125).
    pub const SOFT_RESET: u8 = 0x08;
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
    /// Extended NVM Backup/Restore, with 32-bit offsets (read-only here, D62).
    pub const NVM_EXT_BACKUP_RESTORE: u8 = 0x3D;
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

/// D62: the only functions the host ever sends. The two NVM functions (0x2E, 0x3D) are allowed
/// only because their builders have no write form; there is still no encoder for SetDefault,
/// failed-node handling, learn mode, NVM write or firmware update. Soft Reset (0x08) restarts
/// the chip and keeps the network (D125).
pub const ALLOWED: &[u8] = &[
    0x02, 0x05, 0x07, 0x08, 0x0B, 0x10, 0x13, 0x15, 0x20, 0x2E, 0x3D, 0x41, 0x4A, 0x4B,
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

// ---------------------------------------------------------------------------------------------
// Layouts. The Silicon Labs Host API Specification could not be fetched in this build, so every
// layout below is taken from Z-Wave JS (MIT), `packages/serial/src/serialapi/...`, used for facts
// only. Each builder and parser names its file. The frame payload here is what follows FUNC.
// ---------------------------------------------------------------------------------------------

/// The callback id Lar puts in Add/Remove Node requests. Zero would mean "no callback", so the
/// status frames that follow carry this value as their first byte.
pub const PAIRING_CALLBACK_ID: u8 = 0x01;

/// Flag in the Add/Remove Node mode byte: use full transmit power.
const NODE_HIGH_POWER: u8 = 0x80;
/// Flag in the Add/Remove Node mode byte: reach nodes through other nodes.
const NODE_NETWORK_WIDE: u8 = 0x40;

/// The least `n` bytes of a frame's payload, or a protocol error naming `what`.
fn need<'a>(frame: &'a Frame, funcs: &[u8], n: usize, what: &str) -> Result<&'a [u8], Error> {
    if !funcs.contains(&frame.func) {
        return Err(Error::Protocol(format!(
            "{what}: unexpected function 0x{:02X}",
            frame.func
        )));
    }
    if frame.payload.len() < n {
        return Err(Error::Protocol(format!(
            "{what}: {} bytes where at least {n} are needed",
            frame.payload.len()
        )));
    }
    Ok(&frame.payload)
}

/// Node ids from a bitmask: bit `i` of byte `k` is node `k * 8 + i + 1`.
fn nodes_from_bitmask(mask: &[u8]) -> Vec<NodeId> {
    let mut out = Vec::new();
    for (k, byte) in mask.iter().enumerate() {
        for i in 0..8 {
            if byte & (1 << i) != 0 {
                out.push((k * 8 + i + 1) as NodeId);
            }
        }
    }
    out
}

/// Serial API Get Capabilities.
pub fn get_serial_api_capabilities() -> Frame {
    Frame::request(func::GET_SERIAL_API_CAPABILITIES, vec![])
}
/// Parses the reply to [`get_serial_api_capabilities`].
///
/// Layout (Z-Wave JS `capability/GetSerialApiCapabilitiesMessages.ts`): app version major and
/// minor, manufacturer id, product type, product id (each 16-bit big endian), then a bitmask of up
/// to 32 bytes in which bit `i` of byte `k` means function `k * 8 + i + 1`.
pub fn parse_serial_api_capabilities(frame: &Frame) -> Result<SerialApiCapabilities, Error> {
    let p = need(
        frame,
        &[func::GET_SERIAL_API_CAPABILITIES],
        8,
        "serial api capabilities",
    )?;
    let mask = &p[8..p.len().min(8 + 32)];
    Ok(SerialApiCapabilities {
        app_version: (p[0], p[1]),
        manufacturer_id: u16::from_be_bytes([p[2], p[3]]),
        product_type: u16::from_be_bytes([p[4], p[5]]),
        product_id: u16::from_be_bytes([p[6], p[7]]),
        supported: nodes_from_bitmask(mask)
            .into_iter()
            .filter_map(|n| u8::try_from(n).ok())
            .collect(),
    })
}

/// Serial API Soft Reset (D125): the stick's Z-Wave chip restarts, as after a power cycle. The
/// network, its nodes and its keys stay in the stick's NVM. The stick only ACKs; it then starts
/// again and its Serial API is not ready for a moment (Z-Wave JS `Driver.softReset` waits for
/// the Serial API Started frame, or 1.5 s on older sticks). On sticks whose chip speaks USB
/// itself, the port also disappears and comes back.
pub fn soft_reset() -> Frame {
    Frame::request(func::SOFT_RESET, vec![])
}

/// Get Version.
pub fn get_version() -> Frame {
    Frame::request(func::GET_VERSION, vec![])
}
/// Parses the reply to [`get_version`].
///
/// Layout (Z-Wave JS `capability/GetControllerVersionMessages.ts`): a zero-terminated ASCII
/// string such as "Z-Wave 7.21", then the library type byte.
pub fn parse_version(frame: &Frame) -> Result<Version, Error> {
    let p = need(frame, &[func::GET_VERSION], 2, "version")?;
    let end = p
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::Protocol("version: the text has no end".into()))?;
    let library_type = *p
        .get(end + 1)
        .ok_or_else(|| Error::Protocol("version: no library type byte".into()))?;
    Ok(Version {
        library: String::from_utf8_lossy(&p[..end]).into_owned(),
        library_type,
    })
}

/// Memory Get Id.
pub fn memory_get_id() -> Frame {
    Frame::request(func::MEMORY_GET_ID, vec![])
}
/// Parses the reply to [`memory_get_id`].
///
/// Layout (Z-Wave JS `memory/GetControllerIdMessages.ts`): home id (32-bit big endian), then the
/// node id of the stick (one byte with 8-bit node ids).
pub fn parse_memory_get_id(frame: &Frame) -> Result<(HomeId, NodeId), Error> {
    let p = need(frame, &[func::MEMORY_GET_ID], 5, "memory get id")?;
    // A stick still set to 16-bit node ids answers with two id bytes (Jim's 7.23 stick did,
    // after Z-Wave JS: `cb 15 44 ad 00 01`).
    let node = match p.get(5) {
        Some(&low) => u16::from_be_bytes([p[4], low]),
        None => NodeId::from(p[4]),
    };
    Ok((HomeId(u32::from_be_bytes([p[0], p[1], p[2], p[3]])), node))
}

/// Get Controller Capabilities.
pub fn get_controller_capabilities() -> Frame {
    Frame::request(func::GET_CONTROLLER_CAPABILITIES, vec![])
}
/// Parses the reply to [`get_controller_capabilities`]: one flags byte.
pub fn parse_controller_capabilities(frame: &Frame) -> Result<u8, Error> {
    let p = need(
        frame,
        &[func::GET_CONTROLLER_CAPABILITIES],
        1,
        "controller capabilities",
    )?;
    Ok(p[0])
}

/// Serial API Get Init Data.
pub fn get_init_data() -> Frame {
    Frame::request(func::GET_SERIAL_API_INIT_DATA, vec![])
}
/// Parses the reply to [`get_init_data`].
///
/// Layout (Z-Wave JS `capability/GetSerialApiInitDataMessages.ts`): API version, capabilities,
/// bitmask length (29 for a controller), the node bitmask, then chip type and chip version. The
/// chip bytes are optional; a stick that omits them gives 0.
pub fn parse_init_data(frame: &Frame) -> Result<InitData, Error> {
    let p = need(frame, &[func::GET_SERIAL_API_INIT_DATA], 3, "init data")?;
    let mask_len = usize::from(p[2]);
    let mask = p
        .get(3..3 + mask_len)
        .ok_or_else(|| Error::Protocol("init data: the node bitmask is cut short".into()))?;
    Ok(InitData {
        api_version: p[0],
        capabilities: p[1],
        nodes: nodes_from_bitmask(mask),
        chip_type: p.get(3 + mask_len).copied().unwrap_or(0),
        chip_version: p.get(4 + mask_len).copied().unwrap_or(0),
    })
}

/// Get Node Protocol Info.
pub fn get_node_protocol_info(node: NodeId) -> Frame {
    // 8-bit node ids everywhere (D62); a larger id is not a classic node and cannot be asked for.
    Frame::request(func::GET_NODE_PROTOCOL_INFO, vec![node as u8])
}
/// Parses the reply to [`get_node_protocol_info`].
///
/// Layout (Z-Wave JS `core/src/definitions/NodeInfo.ts`, `parseNodeProtocolInfo`, and
/// `network-mgmt/GetNodeProtocolInfoMessages.ts`): byte 0 bit 7 listening; byte 1 bits 6..5
/// non-zero means frequently listening (1000 ms or 250 ms beam), bit 2 means a specific device
/// class byte is present; byte 3 basic, byte 4 generic, byte 5 specific class.
pub fn parse_node_protocol_info(frame: &Frame) -> Result<NodeProtocolInfo, Error> {
    let p = need(
        frame,
        &[func::GET_NODE_PROTOCOL_INFO],
        5,
        "node protocol info",
    )?;
    let has_specific = p[1] & 0b100 != 0;
    Ok(NodeProtocolInfo {
        listening: p[0] & 0x80 != 0,
        frequently_listening: p[1] & 0x60 != 0,
        basic: p[3],
        generic: p[4],
        specific: if has_specific {
            p.get(5).copied().unwrap_or(0)
        } else {
            0
        },
    })
}

/// Serial API Setup sub-command: list the supported sub-commands.
const SETUP_GET_SUPPORTED: u8 = 0x01;
/// Serial API Setup sub-command: read the RF region.
const SETUP_GET_RF_REGION: u8 = 0x20;
/// Serial API Setup sub-command: choose the node id size.
const SETUP_SET_NODE_ID_TYPE: u8 = 0x80;
/// Serial API Setup argument: node ids are one byte.
const NODE_ID_TYPE_8BIT: u8 = 0x01;

/// Serial API Setup: which sub-commands the stick supports.
///
/// Sub-command ids and layouts: Z-Wave JS `capability/SerialAPISetupMessages.ts`. A reply starts
/// with the sub-command id; an unsupported sub-command comes back as id 0x00.
pub fn setup_supported() -> Frame {
    Frame::request(func::SERIAL_API_SETUP, vec![SETUP_GET_SUPPORTED])
}
/// Parses the reply to [`setup_supported`] into the supported sub-command ids.
///
/// One data byte is a plain flag set in which each sub-command id is its own bit (0x01, 0x02,
/// 0x04 ... 0x80). Several data bytes are a bitmask in which bit `i` of byte `k` is sub-command
/// `k * 8 + i + 1`. Z-Wave JS notes that SDK before 7.19.1 shifted the long form by one bit; this
/// follows the specification and does not shift. Get Supported (0x01) is always in the result.
pub fn parse_setup_supported(frame: &Frame) -> Result<Vec<u8>, Error> {
    let p = need(frame, &[func::SERIAL_API_SETUP], 2, "serial api setup")?;
    if p[0] != SETUP_GET_SUPPORTED {
        return Err(Error::Protocol(format!(
            "serial api setup: reply for sub-command 0x{:02X}, not 0x01",
            p[0]
        )));
    }
    let mut out: Vec<u8> = if p.len() == 2 {
        (0..8u8)
            .map(|i| 1u8 << i)
            .filter(|bit| p[1] & bit != 0)
            .collect()
    } else {
        // p[1] is the old one-byte bitmask; the extended bitmask follows it (Z-Wave JS
        // `SerialAPISetupMessages.ts`, `GetSupportedCommandsResponse`: `subarray(1)` of the payload
        // after the sub-command). Bit 0 is command 1 from SDK 7.19.1 on. Found on Jim's 7.23 stick,
        // whose reply is `01 ff 9f 80 37 80 …`: reading from p[1] shifted every id by 8.
        nodes_from_bitmask(&p[2..])
            .into_iter()
            .filter_map(|n| u8::try_from(n).ok())
            .collect()
    };
    if !out.contains(&SETUP_GET_SUPPORTED) {
        out.insert(0, SETUP_GET_SUPPORTED);
    }
    Ok(out)
}
/// Serial API Setup: read the RF region.
pub fn setup_rf_region() -> Frame {
    Frame::request(func::SERIAL_API_SETUP, vec![SETUP_GET_RF_REGION])
}
/// Parses the reply to [`setup_rf_region`]: the region byte.
pub fn parse_setup_rf_region(frame: &Frame) -> Result<u8, Error> {
    let p = need(frame, &[func::SERIAL_API_SETUP], 2, "rf region")?;
    if p[0] != SETUP_GET_RF_REGION {
        return Err(Error::Rejected("the RF region read"));
    }
    Ok(p[1])
}
/// Serial API Setup: use 8-bit node ids.
pub fn setup_node_id_type_8bit() -> Frame {
    Frame::request(
        func::SERIAL_API_SETUP,
        vec![SETUP_SET_NODE_ID_TYPE, NODE_ID_TYPE_8BIT],
    )
}
/// Parses the reply to a Serial API Setup command that only says OK or not.
///
/// An "unsupported" reply (sub-command id 0x00) counts as not OK.
pub fn parse_setup_ok(frame: &Frame) -> Result<bool, Error> {
    let p = need(frame, &[func::SERIAL_API_SETUP], 1, "serial api setup")?;
    if p[0] == 0x00 {
        return Ok(false);
    }
    let flag = p
        .get(1)
        .ok_or_else(|| Error::Protocol("serial api setup: no result byte".into()))?;
    Ok(*flag != 0)
}

/// Set RF Receive Mode: the radio on or off.
pub fn set_rf_receive_mode(on: bool) -> Frame {
    // Z-Wave JS `misc/SetRFReceiveModeMessages.ts`: one byte, 1 for on and 0 for off.
    Frame::request(func::SET_RF_RECEIVE_MODE, vec![u8::from(on)])
}
/// Parses the reply to [`set_rf_receive_mode`]: whether the stick did it.
pub fn parse_rf_receive_mode(frame: &Frame) -> Result<bool, Error> {
    let p = need(frame, &[func::SET_RF_RECEIVE_MODE], 1, "rf receive mode")?;
    Ok(p[0] != 0)
}

/// The most command bytes a SendData frame holds (frame limit minus node, length, options, id).
const MAX_SEND_PAYLOAD: usize = 248;

/// Send Data to a node.
///
/// Layout (Z-Wave JS `transport/SendDataMessages.ts`): node id, command length, the command,
/// transmit options, callback id. A command over 248 bytes is cut; real commands are under 60.
pub fn send_data(node: NodeId, payload: &[u8], tx_options: u8, callback_id: u8) -> Frame {
    let payload = &payload[..payload.len().min(MAX_SEND_PAYLOAD)];
    let mut p = Vec::with_capacity(payload.len() + 4);
    p.push(node as u8); // 8-bit node ids (D62)
    p.push(payload.len() as u8); // at most 248 by the cut above
    p.extend_from_slice(payload);
    p.push(tx_options);
    p.push(callback_id);
    Frame::request(func::SEND_DATA, p)
}
/// Parses the response to [`send_data`]: whether the stick accepted it.
pub fn parse_send_data_response(frame: &Frame) -> Result<bool, Error> {
    let p = need(frame, &[func::SEND_DATA], 1, "send data response")?;
    Ok(p[0] != 0)
}
/// Parses the callback of [`send_data`]: the callback id and how it ended.
///
/// Layout (Z-Wave JS `transport/SendDataMessages.ts`): callback id, transmit status (0 OK,
/// 1 no ACK, 2 fail, 3 not idle, 4 no route), then an optional transmit report that Lar ignores.
pub fn parse_send_data_callback(frame: &Frame) -> Result<(u8, TxStatus), Error> {
    let p = need(frame, &[func::SEND_DATA], 2, "send data callback")?;
    let status = match p[1] {
        0x00 => TxStatus::Ok,
        0x01 => TxStatus::NoAck,
        0x02 => TxStatus::Fail,
        0x04 => TxStatus::NoRoute,
        other => TxStatus::Other(other),
    };
    Ok((p[0], status))
}

/// NVM Backup/Restore sub-command: open.
const NVM_OPEN: u8 = 0x00;
/// NVM Backup/Restore sub-command: read.
const NVM_READ: u8 = 0x01;
/// NVM Backup/Restore sub-command: close.
const NVM_CLOSE: u8 = 0x03;

/// NVM Backup/Restore (function 0x2E, 16-bit offsets).
///
/// Layout (Z-Wave JS `nvm/NVMOperationsMessages.ts`): sub-command (0 open, 1 read, 3 close). Open
/// and Close carry nothing more. A read adds the length byte and a **16-bit** big-endian offset.
/// That reaches 64 KiB only; an offset above 0xFFFF is cut to 16 bits. The backup code (card BK)
/// uses [`nvm_ext`] (0x3D) instead when the stick's capabilities list that function. There is no
/// write (D62).
pub fn nvm(op: NvmOp) -> Frame {
    let payload = match op {
        NvmOp::Open => vec![NVM_OPEN],
        NvmOp::Close => vec![NVM_CLOSE],
        NvmOp::Read { offset, len } => {
            let o = (offset as u16).to_be_bytes();
            vec![NVM_READ, len, o[0], o[1]]
        }
    };
    Frame::request(func::NVM_BACKUP_RESTORE, payload)
}
/// Parses the reply to [`nvm`].
///
/// Layout: status, data length, 16-bit offset (or the size, in the reply to Open), then the data.
/// Status 0 is OK, 0xFF is the end of the NVM, others are errors.
pub fn parse_nvm(frame: &Frame) -> Result<NvmReply, Error> {
    let p = need(frame, &[func::NVM_BACKUP_RESTORE], 2, "nvm reply")?;
    let size = match p.get(2..4) {
        Some(b) => u32::from(u16::from_be_bytes([b[0], b[1]])),
        None => 0,
    };
    nvm_reply(p, 4, size)
}

/// Shared tail of both NVM replies: the data starts at `data_at` and is `p[1]` bytes long.
fn nvm_reply(p: &[u8], data_at: usize, size: u32) -> Result<NvmReply, Error> {
    let len = usize::from(p[1]);
    let data = if len > 0 {
        p.get(data_at..data_at + len)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| {
                Error::Protocol(format!(
                    "nvm reply: {} data bytes where {len} are announced",
                    p.len().saturating_sub(data_at)
                ))
            })?
    } else {
        Vec::new()
    };
    Ok(NvmReply {
        status: p[0],
        size,
        data,
    })
}

/// Extended NVM Backup/Restore (function 0x3D, 32-bit offsets), read-only.
///
/// Layout (Z-Wave JS `nvm/ExtendedNVMOperationsMessages.ts`): sub-command (0 open, 1 read,
/// 3 close). Open and Close carry nothing more. A read adds the length byte and a 32-bit
/// big-endian offset. There is no write (D62).
pub fn nvm_ext(op: NvmOp) -> Frame {
    let payload = match op {
        NvmOp::Open => vec![NVM_OPEN],
        NvmOp::Close => vec![NVM_CLOSE],
        NvmOp::Read { offset, len } => {
            let o = offset.to_be_bytes();
            vec![NVM_READ, len, o[0], o[1], o[2], o[3]]
        }
    };
    Frame::request(func::NVM_EXT_BACKUP_RESTORE, payload)
}
/// Parses the reply to [`nvm_ext`].
///
/// Layout (same file): status, data length, 32-bit offset (or the size, in the reply to Open),
/// then the data. In the reply to Open the data is a bitmask of supported sub-commands. Status 0
/// is OK, 0xFF is the end of the NVM, 4 means the sub-command is not supported.
pub fn parse_nvm_ext(frame: &Frame) -> Result<NvmReply, Error> {
    let p = need(
        frame,
        &[func::NVM_EXT_BACKUP_RESTORE],
        2,
        "extended nvm reply",
    )?;
    let size = match p.get(2..6) {
        Some(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    };
    nvm_reply(p, 6, size)
}

/// Add/Remove Node mode value: any device.
const NODE_MODE_ANY: u8 = 0x01;
/// Add/Remove Node mode value: stop.
const NODE_MODE_STOP: u8 = 0x05;

/// Add Node To Network. The high-power and network-wide flags are set.
///
/// Layout (Z-Wave JS `network-mgmt/AddNodeToNetworkRequest.ts`): a mode byte (1 any, 5 stop) with
/// flag 0x80 for high power and 0x40 for network wide, then the callback id. Z-Wave JS also sets
/// both flags on Stop, and so does this.
pub fn add_node(mode: AddMode) -> Frame {
    let m = match mode {
        AddMode::Any => NODE_MODE_ANY,
        AddMode::Stop => NODE_MODE_STOP,
    };
    Frame::request(
        func::ADD_NODE_TO_NETWORK,
        vec![m | NODE_HIGH_POWER | NODE_NETWORK_WIDE, PAIRING_CALLBACK_ID],
    )
}
/// Parses a status callback of [`add_node`].
///
/// Layout (same file): callback id, status (1 ready, 2 node found, 3 adding slave, 4 adding
/// controller, 5 protocol done, 6 done, 7 failed). Adding a slave carries a node information
/// frame: node id, length, basic, generic, specific class, then the command class list. The list
/// ends at the 0xEF marker (the controlled classes after it are dropped); a two-byte extended id
/// (0xF1 and up) keeps only its first byte. Done carries the node id. Adding a controller comes
/// back as `Other(4)`.
pub fn parse_add_node_status(frame: &Frame) -> Result<AddStatus, Error> {
    let p = need(frame, &[func::ADD_NODE_TO_NETWORK], 2, "add node status")?;
    Ok(match p[1] {
        1 => AddStatus::Ready,
        2 => AddStatus::NodeFound,
        3 => {
            if p.len() < 4 {
                return Err(Error::Protocol(
                    "add node status: no node information".into(),
                ));
            }
            let len = usize::from(p[3]);
            let nif = p.get(4..4 + len).filter(|n| n.len() >= 3).ok_or_else(|| {
                Error::Protocol("add node status: node information is cut short".into())
            })?;
            let mut command_classes = Vec::new();
            let mut i = 3;
            while i < nif.len() && nif[i] != 0xEF {
                command_classes.push(nif[i]);
                i += if nif[i] >= 0xF1 { 2 } else { 1 };
            }
            AddStatus::AddingSlave {
                node: NodeId::from(p[2]),
                generic: nif[1],
                specific: nif[2],
                command_classes,
            }
        }
        5 => AddStatus::ProtocolDone,
        6 => AddStatus::Done {
            node: NodeId::from(p.get(2).copied().unwrap_or(0)),
        },
        7 => AddStatus::Failed,
        other => AddStatus::Other(other),
    })
}

/// Remove Node From Network.
pub fn remove_node(mode: RemoveMode) -> Frame {
    // Same mode byte, flags and callback id as Add Node (Z-Wave JS
    // `network-mgmt/RemoveNodeFromNetworkRequest.ts`).
    let m = match mode {
        RemoveMode::Any => NODE_MODE_ANY,
        RemoveMode::Stop => NODE_MODE_STOP,
    };
    Frame::request(
        func::REMOVE_NODE_FROM_NETWORK,
        vec![m | NODE_HIGH_POWER | NODE_NETWORK_WIDE, PAIRING_CALLBACK_ID],
    )
}
/// Parses a status callback of [`remove_node`].
///
/// Layout (same file): callback id, status (1 ready, 2 node found, 3 removing slave, 4 removing
/// controller, 6 done, 7 failed; 5 is a reserved value some sticks send when removal stops, and
/// comes back as `Other(5)`). Removing carries the node id; Done may carry one, and gives 0 when
/// it does not.
pub fn parse_remove_node_status(frame: &Frame) -> Result<RemoveStatus, Error> {
    let p = need(
        frame,
        &[func::REMOVE_NODE_FROM_NETWORK],
        2,
        "remove node status",
    )?;
    let node = || -> Result<NodeId, Error> {
        p.get(2)
            .map(|&n| NodeId::from(n))
            .ok_or_else(|| Error::Protocol("remove node status: no node id".into()))
    };
    Ok(match p[1] {
        1 => RemoveStatus::Ready,
        2 => RemoveStatus::NodeFound,
        3 => RemoveStatus::RemovingSlave { node: node()? },
        4 => RemoveStatus::RemovingController { node: node()? },
        6 => RemoveStatus::Done {
            node: NodeId::from(p.get(2).copied().unwrap_or(0)),
        },
        7 => RemoveStatus::Failed,
        other => RemoveStatus::Other(other),
    })
}

/// Turns the RSSI byte after a command into a value, or `None` when the stick sent none or one of
/// the three marker values (125 below sensitivity, 126 saturated, 127 not available), which are
/// `RssiError` in Z-Wave JS `core/src/definitions/RSSI.ts`.
fn rssi_at(p: &[u8], at: usize) -> Option<i8> {
    let v = *p.get(at)? as i8;
    (v < 125).then_some(v)
}

/// Parses a frame from a node (function 0x04 or 0xA8).
///
/// Layout of 0x04 (Z-Wave JS `application/ApplicationCommandRequest.ts`): receive status, source
/// node, command length, the command, then an optional RSSI byte. Layout of 0xA8 (same directory,
/// `BridgeApplicationCommandRequest.ts`): receive status, destination node, source node, command
/// length, the command, a multicast-list length and that many bytes, then an optional RSSI byte.
pub fn parse_application_command(frame: &Frame) -> Result<ApplicationCommand, Error> {
    let p = need(
        frame,
        &[
            func::APPLICATION_COMMAND_HANDLER,
            func::BRIDGE_APPLICATION_COMMAND_HANDLER,
        ],
        3,
        "application command",
    )?;
    let bridge = frame.func == func::BRIDGE_APPLICATION_COMMAND_HANDLER;
    let (source, len_at) = if bridge { (p[2], 3) } else { (p[1], 2) };
    let len = usize::from(
        *p.get(len_at)
            .ok_or_else(|| Error::Protocol("application command: no length byte".into()))?,
    );
    let start = len_at + 1;
    let payload = p
        .get(start..start + len)
        .ok_or_else(|| Error::Protocol("application command: the command is cut short".into()))?
        .to_vec();
    let mut next = start + len;
    if bridge {
        let mc =
            usize::from(*p.get(next).ok_or_else(|| {
                Error::Protocol("application command: no multicast length".into())
            })?);
        next += 1 + mc;
        if p.len() < next {
            return Err(Error::Protocol(
                "application command: the multicast list is cut short".into(),
            ));
        }
    }
    Ok(ApplicationCommand {
        source: NodeId::from(source),
        rx_status: p[0],
        payload,
        rssi: rssi_at(p, next),
    })
}
