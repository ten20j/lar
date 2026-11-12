//! Supervision (0x6C): the Get Lar answers, and the Report it sends (card CC).
//! Source: Z-Wave Alliance Application CC specification, Supervision CC: Get 0x01
//! (status-updates bit 7, session id bits 5..0, length, wrapped command), Report 0x02
//! (flags with session id, status, duration).

use super::{CcError, ids};

const GET: u8 = 0x01;
const REPORT: u8 = 0x02;
/// Status SUCCESS.
const SUCCESS: u8 = 0xFF;

/// A Supervision Get, with the command it wraps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupervisionGet {
    /// The session id to answer with.
    pub session_id: u8,
    /// The sender wants status updates.
    pub status_updates: bool,
    /// The wrapped command.
    pub inner: Vec<u8>,
}

/// Reads a Supervision Get. `Ok(None)`: some other Supervision command.
pub fn parse_supervision_get(cmd: &[u8]) -> Result<Option<SupervisionGet>, CcError> {
    if cmd.len() < 2 {
        return Err(CcError::Short("supervision"));
    }
    if cmd[1] != GET {
        return Ok(None);
    }
    if cmd.len() < 4 {
        return Err(CcError::Short("supervision get"));
    }
    let len = usize::from(cmd[3]);
    let Some(inner) = cmd.get(4..4 + len) else {
        return Err(CcError::Short("supervision get payload"));
    };
    Ok(Some(SupervisionGet {
        session_id: cmd[2] & 0x3F,
        status_updates: cmd[2] & 0x80 != 0,
        inner: inner.to_vec(),
    }))
}

/// A Supervision Report with status SUCCESS for `session_id`.
pub fn supervision_report_success(session_id: u8) -> Vec<u8> {
    // No more status updates, duration 0.
    vec![ids::SUPERVISION, REPORT, session_id & 0x3F, SUCCESS, 0x00]
}
